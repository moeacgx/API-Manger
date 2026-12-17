import { CatalogApiError, catalogRequest, isUsableVersion } from './catalog'

export const resources = ['catalog', 'tokens'] as const
export type Resource = typeof resources[number]
export type SyncPhase = 'disconnected' | 'blocked' | 'idle' | 'queued' | 'running' | 'failed' | 'ready'
export interface TokenSummary {
  id: number
  name: string
  group: string
  group_mode?: 'inherit' | 'explicit' | 'auto' | null
  group_ids: number[]
  auto_groups: string[] | null
  linked_group_keys?: string[]
  status: number
}

export interface SyncState {
  phase: SyncPhase
  attempted_at: string | null
  success_at: string | null
  count: number | null
  revision: string | null
  snapshot_id: string | null
  failure: 'timeout' | 'limited' | 'rejected' | 'incomplete' | 'unavailable' | null
  items: TokenSummary[] | null
}

export interface AccountSync {
  site_id: string
  account_id: string
  connection_version: number | null
  grant_generation: string | null
  can_refresh: boolean
  token_group_keys?: string[]
  resources: Record<Resource, SyncState>
}

function syncPath(site: string, account: string) {
  return `/sites/${encodeURIComponent(site)}/accounts/${encodeURIComponent(account)}/sync`
}

function validRevision(value: unknown) {
  return typeof value === 'string' && /^[1-9]\d{0,18}$/.test(value)
}

function validToken(item: TokenSummary) {
  const validLabel = (value: string) =>
    value.trim() !== '' && value.length <= 200 && !/[\u0000-\u001f\u007f]/.test(value)
  return item && isUsableVersion(item.id) && typeof item.name === 'string' && typeof item.group === 'string' &&
    (item.group_mode == null || ['inherit', 'explicit', 'auto'].includes(item.group_mode)) &&
    item.name.length <= 200 && !/[\u0000-\u001f\u007f]/.test(item.name) &&
    item.group.length <= 1024 && !/[\u0000-\u001f\u007f]/.test(item.group) &&
    Array.isArray(item.group_ids) && item.group_ids.every(isUsableVersion) && Number.isInteger(item.status) &&
    (item.auto_groups === null || (Array.isArray(item.auto_groups) && item.auto_groups.every(name => typeof name === 'string' && validLabel(name)))) &&
    (item.linked_group_keys === undefined ||
      (Array.isArray(item.linked_group_keys) && item.linked_group_keys.every(key => typeof key === 'string' && validLabel(key))))
}

function validState(state: SyncState, includeTokens: boolean) {
  if (!state || !['disconnected', 'blocked', 'idle', 'queued', 'running', 'failed', 'ready'].includes(state.phase)) return false
  if (['disconnected', 'blocked', 'idle'].includes(state.phase)) {
    if (state.revision !== null || state.count !== null) return false
  } else if (!validRevision(state.revision)) return false
  if (state.count === null) {
    return state.phase !== 'ready' && state.snapshot_id === null && state.success_at === null && state.items === null
  }
  if (!Number.isSafeInteger(state.count) || state.count < 0 || !validRevision(state.snapshot_id) ||
      !state.success_at || !Number.isFinite(Date.parse(state.success_at))) return false
  return includeTokens
    ? Array.isArray(state.items) && state.items.length === state.count && state.items.every(validToken)
    : state.items === null
}

export async function readAccountSync(site: string, account: string, tokens: boolean, signal: AbortSignal) {
  const data = await catalogRequest<AccountSync>(`${syncPath(site, account)}?tokens=${tokens}`, { signal })
  if (!data || data.site_id !== site || data.account_id !== account || typeof data.can_refresh !== 'boolean' ||
      (data.connection_version !== null && !isUsableVersion(data.connection_version)) ||
      (data.grant_generation !== null && !validRevision(data.grant_generation)) ||
      (data.token_group_keys !== undefined && (!Array.isArray(data.token_group_keys) || data.token_group_keys.some(key => typeof key !== 'string' || !key))) ||
      !data.resources || !validState(data.resources.catalog, false) || !validState(data.resources.tokens, tokens)) {
    throw new CatalogApiError('invalid_response')
  }
  return data
}

export function refreshAccountSync(data: AccountSync, kinds: Resource[], signal: AbortSignal) {
  return catalogRequest<void>(syncPath(data.site_id, data.account_id), {
    method: 'POST', signal, successStatus: 204,
    body: {
      account_id: data.account_id,
      connection_version: data.connection_version,
      grant_generation: data.grant_generation,
      resources: kinds,
    },
  })
}
