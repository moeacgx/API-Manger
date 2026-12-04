import { flushPromises } from '@vue/test-utils'
import { describe, expect, it, vi } from 'vitest'
import { CatalogApiError } from '@/api/catalog'
import type { PreviewResponse } from '@/api/taxonomy'
import { useTaxonomyPreview, validatePreviewFor, type PreviewExpectation } from './useTaxonomyPreview'

const expected: PreviewExpectation = { siteId: 's1', groupId: 'g1', groupVersion: 3, policyVersion: 5 }

function body(over: { data?: Record<string, unknown>; instructions?: unknown[]; measured?: boolean } = {}): PreviewResponse {
  return {
    preview: {
      context_digest: 'd',
      contract: 'c',
      instructions: (over.instructions ?? [
        { kind: 'tag', key: 'm2_fixture', rule_version: 2, text: '已填充模板：同一上游分组' },
      ]) as never,
      data: {
        schema: 'catalog.taxonomy.v1',
        site_id: 's1',
        site_version: 1,
        group_id: 'g1',
        group_version: 3,
        group_name: '同一上游分组',
        group_description: '',
        confirmed_category_key: 'codex',
        confirmed_tag_keys: ['m2_fixture'],
        models: [],
        external_evidence_ids: [],
        evidence: [],
        policy: { version: 5, template: 't', rules: [] },
        ...over.data,
      } as never,
      issued_at: '2026-12-04T00:00:00Z',
      expires_at: '2026-12-04T00:15:00Z',
    },
    provider: 'deterministic_fixture',
    measured: over.measured ?? false,
  }
}

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (error: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

function setup() {
  const fetchTaxonomyPreview = vi.fn<(groupId: string, options?: { signal?: AbortSignal }) => Promise<PreviewResponse>>()
  const preview = useTaxonomyPreview({ api: { fetchTaxonomyPreview } })
  return { fetchTaxonomyPreview, preview }
}

describe('预览严格校验', () => {
  it('合法响应映射为有界视图，只含分组名、版本与已填充规则文字', () => {
    const result = validatePreviewFor(body(), expected)
    expect(result.ok).toBe(true)
    if (!result.ok) return
    expect(result.view.groupName).toBe('同一上游分组')
    expect(result.view.groupVersion).toBe(3)
    expect(result.view.policyVersion).toBe(5)
    expect(result.view.instructions).toEqual([
      { kind: 'tag', key: 'm2_fixture', ruleVersion: 2, text: '已填充模板：同一上游分组' },
    ])
  })

  it('站点、分组或版本不一致时作废为版本不匹配', () => {
    for (const data of [
      { site_id: 'other' },
      { group_id: 'other' },
      { group_version: 4 },
      { policy: { version: 6, template: 't', rules: [] } },
    ]) {
      expect(validatePreviewFor(body({ data }), expected)).toEqual({ ok: false, reason: 'stale' })
    }
  })

  it('形状不符、超过边界、无条目或声称实测时不出视图', () => {
    expect(validatePreviewFor(body({ measured: true }), expected)).toEqual({ ok: false, reason: 'empty' })
    expect(validatePreviewFor({ provider: 'x', measured: false, preview: null }, expected)).toEqual({
      ok: false,
      reason: 'empty',
    })
    expect(validatePreviewFor(body({ instructions: [] }), expected)).toEqual({ ok: false, reason: 'empty' })
    expect(
      validatePreviewFor(body({ instructions: [{ kind: 'tag', key: 'm2_fixture', rule_version: 2, text: 'x'.repeat(16385) }] }), expected),
    ).toEqual({ ok: false, reason: 'empty' })
    expect(
      validatePreviewFor(body({ instructions: [{ kind: 'tag', key: 'Bad Key', rule_version: 2, text: 'x' }] }), expected),
    ).toEqual({ ok: false, reason: 'empty' })
    expect(
      validatePreviewFor(body({ instructions: Array.from({ length: 129 }, () => ({ kind: 'tag', key: 'm2_fixture', rule_version: 2, text: 'x' })) }), expected),
    ).toEqual({ ok: false, reason: 'empty' })
  })
})

describe('预览状态与竞态', () => {
  it('点击后进入等待，成功显示有界视图', async () => {
    const { fetchTaxonomyPreview, preview } = setup()
    const pending = deferred<PreviewResponse>()
    fetchTaxonomyPreview.mockReturnValue(pending.promise)
    preview.open(expected)
    expect(preview.state.value.phase).toBe('loading')
    pending.resolve(body())
    await flushPromises()
    expect(preview.state.value.phase).toBe('ready')
    expect(preview.state.value.view?.instructions[0]?.key).toBe('m2_fixture')
  })

  it('版本不可用时固定为版本不匹配且不发请求', () => {
    const { fetchTaxonomyPreview, preview } = setup()
    preview.open({ ...expected, policyVersion: 0 })
    expect(preview.state.value.phase).toBe('stale')
    expect(fetchTaxonomyPreview).not.toHaveBeenCalled()
  })

  it('权限拒绝与网络失败给不同固定状态', async () => {
    const { fetchTaxonomyPreview, preview } = setup()
    fetchTaxonomyPreview.mockRejectedValueOnce(new CatalogApiError('forbidden', 403))
    preview.open(expected)
    await flushPromises()
    expect(preview.state.value.phase).toBe('forbidden')
    fetchTaxonomyPreview.mockRejectedValueOnce(new CatalogApiError('network'))
    preview.open(expected)
    await flushPromises()
    expect(preview.state.value.phase).toBe('error')
  })

  it('切组后旧响应作废', async () => {
    const { fetchTaxonomyPreview, preview } = setup()
    const first = deferred<PreviewResponse>()
    const second = deferred<PreviewResponse>()
    fetchTaxonomyPreview.mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise)
    preview.open(expected)
    preview.open({ ...expected, groupId: 'g2' })
    second.resolve(body({ data: { group_id: 'g2', group_name: '另一组' } }))
    await flushPromises()
    first.resolve(body())
    await flushPromises()
    expect(preview.state.value.groupId).toBe('g2')
    expect(preview.state.value.view?.groupName).toBe('另一组')
  })

  it('关闭或停止后旧响应作废；同组再次点击收起', async () => {
    const { fetchTaxonomyPreview, preview } = setup()
    const pending = deferred<PreviewResponse>()
    fetchTaxonomyPreview.mockReturnValue(pending.promise)
    preview.open(expected)
    preview.close()
    pending.resolve(body())
    await flushPromises()
    expect(preview.state.value.phase).toBe('idle')
    fetchTaxonomyPreview.mockResolvedValueOnce(body())
    preview.toggle(expected)
    await flushPromises()
    expect(preview.state.value.phase).toBe('ready')
    preview.toggle(expected)
    expect(preview.state.value.phase).toBe('idle')
    preview.stop()
    preview.open(expected)
    expect(preview.state.value.phase).toBe('idle')
  })

  it('state 记录完整绑定，关闭后清空', async () => {
    const { fetchTaxonomyPreview, preview } = setup()
    fetchTaxonomyPreview.mockResolvedValueOnce(body())
    preview.open(expected)
    await flushPromises()
    expect(preview.state.value.expected).toEqual(expected)
    preview.close()
    expect(preview.state.value.expected).toBeNull()
  })

  it('响应提交前当前绑定已换成新分组版本时不显示，标为版本不匹配', async () => {
    const fetchTaxonomyPreview = vi.fn<
      (groupId: string, options?: { signal?: AbortSignal }) => Promise<PreviewResponse>
    >()
    const current = vi.fn<(binding: PreviewExpectation) => PreviewExpectation | null>(() => ({
      ...expected,
      groupVersion: 4,
    }))
    const preview = useTaxonomyPreview({ api: { fetchTaxonomyPreview }, current })
    const pending = deferred<PreviewResponse>()
    fetchTaxonomyPreview.mockReturnValue(pending.promise)
    preview.open(expected)
    pending.resolve(body())
    await flushPromises()
    expect(preview.state.value.phase).toBe('stale')
    expect(preview.state.value.view).toBeNull()
  })

  it('提交前当前绑定仍是同一版本时正常显示', async () => {
    const fetchTaxonomyPreview = vi.fn<
      (groupId: string, options?: { signal?: AbortSignal }) => Promise<PreviewResponse>
    >()
    const current = vi.fn<(binding: PreviewExpectation) => PreviewExpectation | null>(() => expected)
    const preview = useTaxonomyPreview({ api: { fetchTaxonomyPreview }, current })
    fetchTaxonomyPreview.mockResolvedValueOnce(body())
    preview.open(expected)
    await flushPromises()
    expect(preview.state.value.phase).toBe('ready')
    expect(preview.state.value.view?.groupVersion).toBe(3)
  })
})
