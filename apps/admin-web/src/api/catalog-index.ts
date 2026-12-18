import { CatalogApiError, catalogRequest, type GroupCatalogRow, type PageResult } from './catalog'

export interface IndexRules {
  match_field: 'group' | 'site' | 'both'
  keywords: string[]
}

export interface IndexSettings extends IndexRules {
  version: number
}

export interface IndexMatch extends Pick<GroupCatalogRow,
  'row_id' | 'site_id' | 'site_name' | 'group_name' | 'record_kind' | 'account_name' |
  'channel_id' | 'upstream_key' | 'raw_multiplier'> {
  channel_name: string | null
  source_instance: string | null
  matched_keywords: string[]
}

function parseSettings(value: IndexSettings) {
  if (!value || !Number.isSafeInteger(value.version) || value.version < 0 ||
      !['group', 'site', 'both'].includes(value.match_field) || !Array.isArray(value.keywords) ||
      value.keywords.some(word => typeof word !== 'string' || !word.trim())) {
    throw new CatalogApiError('invalid_response')
  }
  return value
}

export async function fetchIndexSettings(signal: AbortSignal) {
  return parseSettings(await catalogRequest<IndexSettings>('/index-settings', { signal }))
}

export async function saveIndexSettings(expectedVersion: number, rules: IndexRules, signal: AbortSignal) {
  const result = parseSettings(await catalogRequest<IndexSettings>('/index-settings', {
    method: 'PUT', body: { expected_version: expectedVersion, rules }, signal, successStatus: 200,
  }))
  if (result.version !== expectedVersion + 1 || result.match_field !== rules.match_field ||
      result.keywords.length !== rules.keywords.length || result.keywords.some((word, i) => word !== rules.keywords[i])) {
    throw new CatalogApiError('invalid_response')
  }
  return result
}

export async function previewIndexSettings(rules: IndexRules, page: number, signal: AbortSignal) {
  const result = await catalogRequest<PageResult<IndexMatch>>('/index-settings/preview', {
    method: 'POST', body: { page, rules }, signal,
  })
  if (!result || result.page !== page || !Number.isSafeInteger(result.total) || result.total < 0 ||
      !Number.isSafeInteger(result.limit) || result.limit < 1 || !Array.isArray(result.items) ||
      result.items.length !== Math.min(result.limit, Math.max(0, result.total - (page - 1) * result.limit)) ||
      result.items.some(row => !row?.row_id || !Array.isArray(row.matched_keywords) ||
        !row.matched_keywords.length || row.matched_keywords.some(word => !rules.keywords.includes(word)))) {
    throw new CatalogApiError('invalid_response')
  }
  return result
}
