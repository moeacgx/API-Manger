import { describe, expect, it, vi } from 'vitest'
import { CatalogApiError } from '@/api/catalog'
import type { AnalyzeResult } from '@/api/taxonomy'
import { isAnalysisExpired, useGroupAnalysis } from './useGroupAnalysis'

function result(expiresAt = '2026-12-03T00:00:00Z'): AnalyzeResult {
  return {
    outcome: 'recorded',
    provider: 'deterministic_fixture',
    measured: false,
    response: {
      context_digest: 'd',
      schema: 'catalog.taxonomy.v1',
      site_id: 's1',
      group_id: 'g1',
      group_version: 3,
      policy_version: 5,
      decisions: [
        {
          kind: 'tag',
          key: 'codex_plus',
          rule_version: 1,
          verdict: 'insufficient',
          confidence: 0,
          reason: '离线夹具没有证据',
          evidence_keys: [],
        },
      ],
    },
    receipt: { id: 'a1', expires_at: expiresAt },
  }
}

function setup() {
  let counter = 0
  const analyzeGroup = vi.fn<(...args: unknown[]) => Promise<AnalyzeResult>>()
  const api = { analyzeGroup } as unknown as NonNullable<Parameters<typeof useGroupAnalysis>[0]>['api']
  const analysis = useGroupAnalysis({ api, newKey: () => `key-${++counter}` })
  const keys = () => analyzeGroup.mock.calls.map((call) => call[2])
  return { analyzeGroup, analysis, keys }
}

describe('显式分类分析状态', () => {
  it('成功：记录夹具标记，不自动确认或试测', async () => {
    const { analyzeGroup, analysis } = setup()
    analyzeGroup.mockResolvedValue(result())
    await analysis.run('g1', 3, 5)
    const attempt = analysis.attempt.value!
    expect(attempt.phase).toBe('accepted')
    expect(attempt.result?.provider).toBe('deterministic_fixture')
    expect(attempt.result?.measured).toBe(false)
  })

  it('结果未知后重试复用同一操作键并标记为核对；成功后不再发请求', async () => {
    const { analyzeGroup, analysis, keys } = setup()
    analyzeGroup.mockRejectedValueOnce(new CatalogApiError('network'))
    await analysis.run('g1', 3, 5)
    expect(analysis.attempt.value!.phase).toBe('unknown')
    analyzeGroup.mockResolvedValueOnce({ ...result(), outcome: 'already_recorded' })
    await analysis.run('g1', 3, 5)
    expect(keys()).toEqual(['key-1', 'key-1'])
    expect(analysis.attempt.value!.phase).toBe('accepted')
    await analysis.run('g1', 3, 5)
    expect(analyzeGroup).toHaveBeenCalledTimes(2)
  })

  it.each([
    ['timeout', undefined],
    ['failed', 504],
    ['failed', 503],
    ['invalid_response', 200],
  ] as const)('%s（%s）归为结果未知', async (kind, status) => {
    const { analyzeGroup, analysis } = setup()
    analyzeGroup.mockRejectedValue(new CatalogApiError(kind, status))
    await analysis.run('g1', 3, 5)
    expect(analysis.attempt.value!.phase).toBe('unknown')
  })

  it('发送中重复触发不发第二个请求', async () => {
    const { analyzeGroup, analysis } = setup()
    let release: (value: AnalyzeResult) => void = () => {}
    analyzeGroup.mockReturnValue(new Promise<AnalyzeResult>((resolve) => (release = resolve)))
    const first = analysis.run('g1', 3, 5)
    const second = await analysis.run('g1', 3, 5)
    expect(second.ok).toBe(false)
    expect(analyzeGroup).toHaveBeenCalledTimes(1)
    release(result())
    await first
  })

  it('需要发起新分析时才换新键', async () => {
    const { analyzeGroup, analysis, keys } = setup()
    analyzeGroup.mockResolvedValue(result())
    await analysis.run('g1', 3, 5)
    await analysis.startNew('g1', 3, 5)
    expect(keys()).toEqual(['key-1', 'key-2'])
  })

  it('409：保留上一轮草案，未人工重读版本前不再发请求', async () => {
    const { analyzeGroup, analysis, keys } = setup()
    analyzeGroup.mockResolvedValueOnce(result())
    await analysis.run('g1', 3, 5)
    const draft = analysis.attempt.value!.result
    analyzeGroup.mockRejectedValueOnce(new CatalogApiError('conflict', 409, '上下文已变化', 'stale_context'))
    await analysis.startNew('g1', 3, 5)
    expect(analysis.attempt.value!.phase).toBe('conflict')
    expect(analysis.attempt.value!.result).toBe(draft)
    const blocked = await analysis.run('g1', 3, 5)
    expect(blocked.ok).toBe(false)
    expect(analyzeGroup).toHaveBeenCalledTimes(2)
    analyzeGroup.mockResolvedValueOnce(result())
    await analysis.run('g1', 4, 5)
    expect(keys()[2]).toBe('key-3')
    expect(analysis.attempt.value!.phase).toBe('accepted')
  })

  it('服务端明确拒绝：同版本不自动重发，换版本后才是新尝试', async () => {
    const { analyzeGroup, analysis } = setup()
    analyzeGroup.mockRejectedValueOnce(new CatalogApiError('forbidden', 403))
    await analysis.run('g1', 3, 5)
    expect(analysis.attempt.value!.phase).toBe('rejected')
    await analysis.run('g1', 3, 5)
    expect(analyzeGroup).toHaveBeenCalledTimes(1)
  })

  it('切换分组不沿用上一个分组的键或结果', async () => {
    const { analyzeGroup, analysis, keys } = setup()
    analyzeGroup.mockResolvedValue(result())
    await analysis.run('g1', 3, 5)
    await analysis.run('g2', 1, 5)
    expect(keys()).toEqual(['key-1', 'key-2'])
    expect(analysis.attempt.value!.groupId).toBe('g2')
  })

  it('过期判断：到期或时间无法解析都按已过期处理', () => {
    const now = Date.parse('2026-12-02T12:00:00Z')
    expect(isAnalysisExpired('2026-12-03T00:00:00Z', now)).toBe(false)
    expect(isAnalysisExpired('2026-12-02T12:00:00Z', now)).toBe(true)
    expect(isAnalysisExpired('2026-12-01T00:00:00Z', now)).toBe(true)
    expect(isAnalysisExpired('not-a-date', now)).toBe(true)
    expect(isAnalysisExpired(null, now)).toBe(true)
  })
})
