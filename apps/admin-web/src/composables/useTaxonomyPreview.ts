import { getCurrentScope, onScopeDispose, shallowRef } from 'vue'
import { CatalogApiError } from '@/api/catalog'
import { fetchTaxonomyPreview, type PreviewResponse } from '@/api/taxonomy'

// 只读分类预览：一次同源 GET，不调用分析或写命令。
// 显示前严格校验站点/分组 ID、当前分组与政策版本和有界字段；
// 切组、切站、关闭、角色变化或卸载后，旧响应一律作废。

export const PREVIEW_MAX_INSTRUCTIONS = 128
export const PREVIEW_MAX_TEXT_BYTES = 16384
export const PREVIEW_MAX_GROUP_NAME = 200
const KEY_PATTERN = /^[a-z][a-z0-9_]{0,63}$/

export interface PreviewExpectation {
  siteId: string
  groupId: string
  groupVersion: number
  policyVersion: number
}

export interface PreviewInstructionView {
  kind: 'category' | 'tag'
  key: string
  ruleVersion: number
  text: string
}

export interface PreviewView {
  groupName: string
  groupVersion: number
  policyVersion: number
  instructions: PreviewInstructionView[]
}

export type PreviewValidation =
  | { ok: true; view: PreviewView }
  | { ok: false; reason: 'stale' | 'empty' }

export type PreviewPhase = 'idle' | 'loading' | 'ready' | 'stale' | 'forbidden' | 'empty' | 'error'

export interface PreviewState {
  phase: PreviewPhase
  groupId: string | null
  /** 本次预览请求的完整绑定；用于详情刷新后复核站点、分组、分组版本与政策。 */
  expected?: PreviewExpectation | null
  view: PreviewView | null
  error: unknown
}

export interface TaxonomyPreviewApi {
  fetchTaxonomyPreview: (groupId: string, options?: { signal?: AbortSignal }) => Promise<PreviewResponse>
}

export interface UseTaxonomyPreviewOptions {
  api?: TaxonomyPreviewApi
  /** 响应提交前复核的当前绑定；返回 null 表示详情暂不可判定，不据此作废。 */
  current?: (expected: PreviewExpectation) => PreviewExpectation | null
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function byteLength(text: string): number {
  return new TextEncoder().encode(text).length
}

function matchesVersion(value: unknown, expected: number): boolean {
  return Number.isSafeInteger(value) && value === expected
}

/** 严格校验后才给出可展示视图；版本或 IDs 不一致与形状不符分别归为两个固定状态。 */
export function validatePreviewFor(body: unknown, expected: PreviewExpectation): PreviewValidation {
  if (!isRecord(body)) return { ok: false, reason: 'empty' }
  if (body.measured !== false) return { ok: false, reason: 'empty' }
  if (typeof body.provider !== 'string' || body.provider === '' || body.provider.length > 64) {
    return { ok: false, reason: 'empty' }
  }
  if (!isRecord(body.preview)) return { ok: false, reason: 'empty' }
  const data = body.preview.data
  if (!isRecord(data)) return { ok: false, reason: 'empty' }
  if (data.site_id !== expected.siteId || data.group_id !== expected.groupId) {
    return { ok: false, reason: 'stale' }
  }
  if (!matchesVersion(data.group_version, expected.groupVersion)) {
    return { ok: false, reason: 'stale' }
  }
  const policy = data.policy
  if (!isRecord(policy) || !matchesVersion(policy.version, expected.policyVersion)) {
    return { ok: false, reason: 'stale' }
  }
  const groupName = data.group_name
  if (typeof groupName !== 'string' || groupName === '' || groupName.length > PREVIEW_MAX_GROUP_NAME) {
    return { ok: false, reason: 'empty' }
  }
  const instructions = body.preview.instructions
  if (!Array.isArray(instructions) || instructions.length > PREVIEW_MAX_INSTRUCTIONS) {
    return { ok: false, reason: 'empty' }
  }
  const view: PreviewInstructionView[] = []
  for (const instruction of instructions) {
    if (!isRecord(instruction)) return { ok: false, reason: 'empty' }
    const kind = instruction.kind
    const key = instruction.key
    const ruleVersion = instruction.rule_version
    const text = instruction.text
    if (kind !== 'category' && kind !== 'tag') return { ok: false, reason: 'empty' }
    if (typeof key !== 'string' || !KEY_PATTERN.test(key)) return { ok: false, reason: 'empty' }
    if (typeof ruleVersion !== 'number' || !Number.isSafeInteger(ruleVersion) || ruleVersion < 1) {
      return { ok: false, reason: 'empty' }
    }
    if (typeof text !== 'string' || byteLength(text) > PREVIEW_MAX_TEXT_BYTES) {
      return { ok: false, reason: 'empty' }
    }
    view.push({ kind, key, ruleVersion, text })
  }
  if (view.length === 0) return { ok: false, reason: 'empty' }
  return {
    ok: true,
    view: {
      groupName,
      groupVersion: expected.groupVersion,
      policyVersion: expected.policyVersion,
      instructions: view,
    },
  }
}

export function useTaxonomyPreview(options: UseTaxonomyPreviewOptions = {}) {
  const api: TaxonomyPreviewApi = options.api ?? { fetchTaxonomyPreview }
  const state = shallowRef<PreviewState>({
    phase: 'idle',
    groupId: null,
    expected: null,
    view: null,
    error: null,
  })

  let stopped = false
  let controller: AbortController | null = null
  let sequence = 0

  /** 响应提交前的复核：调用方给出当前详情绑定的最新版本。 */
  function bindingChanged(expected: PreviewExpectation): boolean {
    const current = options.current?.(expected)
    if (!current) return false
    return (
      current.siteId !== expected.siteId ||
      current.groupId !== expected.groupId ||
      current.groupVersion !== expected.groupVersion ||
      current.policyVersion !== expected.policyVersion
    )
  }

  function close() {
    controller?.abort()
    controller = null
    sequence++
    state.value = { phase: 'idle', groupId: null, expected: null, view: null, error: null }
  }

  function open(expected: PreviewExpectation) {
    if (stopped) return
    const usable =
      expected.siteId !== '' &&
      expected.groupId !== '' &&
      Number.isSafeInteger(expected.groupVersion) &&
      expected.groupVersion > 0 &&
      Number.isSafeInteger(expected.policyVersion) &&
      expected.policyVersion > 0
    if (!usable) {
      controller?.abort()
      controller = null
      sequence++
      state.value = { phase: 'stale', groupId: expected.groupId || null, expected, view: null, error: null }
      return
    }
    controller?.abort()
    const current = new AbortController()
    controller = current
    const id = ++sequence
    state.value = { phase: 'loading', groupId: expected.groupId, expected, view: null, error: null }
    api.fetchTaxonomyPreview(expected.groupId, { signal: current.signal }).then(
      (body) => {
        if (stopped || id !== sequence) return
        const result = validatePreviewFor(body, expected)
        if (!result.ok) {
          state.value = { phase: result.reason, groupId: expected.groupId, expected, view: null, error: null }
          return
        }
        // 详情刷新可能已经换了分组版本：旧响应即使后来成功，也不能提交为可显示视图。
        if (bindingChanged(expected)) {
          state.value = { phase: 'stale', groupId: expected.groupId, expected, view: null, error: null }
          return
        }
        state.value = { phase: 'ready', groupId: expected.groupId, expected, view: result.view, error: null }
      },
      (error: unknown) => {
        if (stopped || id !== sequence) return
        if (error instanceof CatalogApiError && error.kind === 'cancelled') return
        if (bindingChanged(expected)) {
          state.value = { phase: 'stale', groupId: expected.groupId, expected, view: null, error: null }
          return
        }
        const phase = error instanceof CatalogApiError && error.kind === 'forbidden' ? 'forbidden' : 'error'
        state.value = { phase, groupId: expected.groupId, expected, view: null, error }
      },
    )
  }

  /** 同一分组再次点击收起；换组则直接读取新分组，旧响应由序号与取消作废。 */
  function toggle(expected: PreviewExpectation) {
    if (state.value.groupId === expected.groupId && state.value.phase !== 'idle') close()
    else open(expected)
  }

  function stop() {
    stopped = true
    controller?.abort()
    controller = null
    sequence++
  }

  if (getCurrentScope()) onScopeDispose(stop)

  return { state, open, toggle, close, stop }
}
