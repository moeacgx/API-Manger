import { flushPromises } from '@vue/test-utils'
import { describe, expect, it, vi } from 'vitest'
import type {
  IntakeApi,
  IntakeJob,
  IntakeRule,
  PageResult,
  RulePreview,
} from '@/api/intake'
import { IntakeApiError } from '@/api/intake'
import {
  checkCopy,
  formatMaxMultiplier,
  formatSnapshot,
  groupRules,
  jobStatusCopy,
  matchModeCopy,
  reasonLabel,
  reasonList,
} from '@/lib/intake-format'
import { useIntake } from './useIntake'


function plan(overrides: Partial<IntakeRule['plan']> = {}) {
  return {
    key: 'm1_simulation',
    version: 1,
    executor: 'deterministic_simulation',
    rounds: 3,
    checks: ['availability', 'text_authenticity'] as const,
    ...overrides,
  }
}

function rule(overrides: Partial<IntakeRule> = {}): IntakeRule {
  return {
    id: 'r1',
    version: 4,
    name: 'Codex Plus 入库',
    enabled: true,
    tag_keys: ['codex_plus'],
    match_mode: 'any',
    allow_suggested_tags: false,
    max_multiplier: '0.30',
    plan: { ...plan(), checks: ['availability', 'text_authenticity'] },
    target: { instance_id: 'demo-instance', group_id: 'g-plus' },
    ...overrides,
  }
}

function candidate(overrides: Record<string, unknown> = {}) {
  return {
    line_id: 'l1',
    site_id: 's1',
    group_id: 'g1',
    model_key: 'simulation/pass',
    model_name: 'GPT-5',
    site_name: 'DragonAPI',
    group_name: 'Plus',
    ...overrides,
  }
}

function job(overrides: Partial<IntakeJob> = {}): IntakeJob {
  return {
    id: 'j1',
    source: 'rule',
    rule_id: 'r1',
    rule_version: 4,
    rule_snapshot: null,
    candidate: candidate(),
    max_multiplier: '0.30',
    effective_multiplier: '0.20',
    plan: { ...plan(), checks: ['availability', 'text_authenticity'] },
    created_at: '2026-12-01T08:00:00Z',
    status: 'passed_pending_confirmation',
    completed_rounds: 3,
    reasons: [],
    conflicts: [],
    simulated: true,
    label: '模拟执行结果',
    evidence: [],
    ...overrides,
  }
}

function preview(overrides: Partial<RulePreview> = {}): RulePreview {
  return {
    rule_id: 'r1',
    rule_version: 4,
    total: 1,
    page: 1,
    limit: 25,
    matched_groups: 1,
    eligible_models: 1,
    blocked_models: 0,
    simulated: true,
    items: [
      {
        candidate: candidate(),
        matched: true,
        eligible: true,
        reasons: [],
        conflicts: [],
        effective_multiplier: '0.20',
        suggested_only: false,
      },
    ],
    ...overrides,
  }
}

function page<T>(items: T[]): PageResult<T> {
  return { items, total: items.length, page: 1, limit: 25 }
}

function emptyEnqueue() {
  return { items: [], excluded: [] }
}

function makeApi() {
  return {
    fetchRules: vi.fn(),
    fetchRule: vi.fn(),
    createRule: vi.fn(),
    updateRule: vi.fn(),
    deleteRule: vi.fn(),
    previewRule: vi.fn(),
    enqueueRule: vi.fn(),
    fetchExecution: vi.fn(),
    fetchExecutionItems: vi.fn(),
    createManualJobs: vi.fn(),
    fetchJobs: vi.fn(),
    fetchJob: vi.fn(),
    fetchLineEligibility: vi.fn(),
  }
}

function apiWithDefaults() {
  const api = makeApi()
  api.fetchRules.mockResolvedValue({ items: [rule()] })
  api.fetchJobs.mockResolvedValue(page([job()]))
  api.previewRule.mockResolvedValue(preview())
  api.fetchJob.mockResolvedValue(job())
  api.createRule.mockResolvedValue(rule({ version: 1, enabled: false }))
  api.updateRule.mockResolvedValue(rule({ version: 5 }))
  api.enqueueRule.mockResolvedValue(emptyEnqueue())
  return api
}

function asApi(api: ReturnType<typeof makeApi>): IntakeApi {
  return api as unknown as IntakeApi
}

const categoryOf = (tagKey: string) =>
  tagKey.startsWith('codex') ? 'codex' : tagKey.startsWith('claude') ? 'claude' : null

describe('useIntake：载入、空结果与错误', () => {
  it('autoLoad 关闭时保持 idle，不发任何请求', () => {
    const api = apiWithDefaults()
    const intake = useIntake({ api: asApi(api), autoLoad: false })

    expect(intake.rules.value.phase).toBe('idle')
    expect(api.fetchRules).not.toHaveBeenCalled()
    expect(api.fetchJobs).not.toHaveBeenCalled()
  })

  it('创建后同时取规则与队列；请求只带取消信号，不带任何令牌参数', async () => {
    const api = apiWithDefaults()
    const intake = useIntake({ api: asApi(api) })
    await flushPromises()

    expect(api.fetchRules).toHaveBeenCalledTimes(1)
    expect(api.fetchRules.mock.calls[0]).toHaveLength(1)
    expect(api.fetchJobs).toHaveBeenCalledTimes(1)
    expect(api.fetchJobs.mock.calls[0]).toHaveLength(2)
    expect(intake.rules.value.phase).toBe('ready')
    expect(intake.jobs.value.phase).toBe('ready')
  })

  it('空结果保持 ready 与空列表，不伪造任务', async () => {
    const api = apiWithDefaults()
    api.fetchRules.mockResolvedValue({ items: [] })
    api.fetchJobs.mockResolvedValue(page<IntakeJob>([]))
    const intake = useIntake({ api: asApi(api), autoLoad: false })
    void intake.reload()
    await flushPromises()

    expect(intake.rules.value.phase).toBe('ready')
    expect(intake.rules.value.items).toEqual([])
    expect(intake.jobs.value.phase).toBe('ready')
    expect(intake.jobs.value.items).toEqual([])
    expect(intake.jobs.value.total).toBe(0)
  })

  it('401 与网络失败都留在错误态，不替换成成功或空队列', async () => {
    const api = apiWithDefaults()
    api.fetchRules.mockRejectedValue(new IntakeApiError('unauthorized', 401))
    api.fetchJobs.mockRejectedValue(new IntakeApiError('network'))
    const intake = useIntake({ api: asApi(api), autoLoad: false })
    void intake.reload()
    await flushPromises()

    expect(intake.rules.value.phase).toBe('error')
    expect((intake.rules.value.error as IntakeApiError).kind).toBe('unauthorized')
    expect(intake.jobs.value.phase).toBe('error')
    expect(intake.jobs.value.items).toEqual([])
  })

  it('stop 之后不再发起读取，晚到的响应不写入状态', async () => {
    const api = apiWithDefaults()
    let resolveRules!: (value: unknown) => void
    api.fetchRules.mockReturnValue(new Promise((r) => {
      resolveRules = r
    }))
    const intake = useIntake({ api: asApi(api) })
    await flushPromises()
    expect(intake.rules.value.phase).toBe('loading')

    intake.stop()
    resolveRules({ items: [rule({ id: 'stale' })] })
    await flushPromises()
    expect(intake.rules.value.items).toEqual([])

    await intake.reload()
    expect(api.fetchRules).toHaveBeenCalledTimes(1)
  })
})

describe('useIntake：规则分组、匹配方式与原因说明', () => {
  it('规则按用途分类、再按目标实例与目标分组分组；用途取自标签类别', () => {
    const groups = groupRules(
      [
        rule({ id: 'a', target: { instance_id: 'i1', group_id: null } }),
        rule({ id: 'b', target: { instance_id: 'i2', group_id: null } }),
        rule({ id: 'c', tag_keys: ['claude_max'] }),
        rule({ id: 'd', tag_keys: ['unknown_key'] }),
      ],
      categoryOf,
    )
    expect(groups.map((item) => item.purposeKey)).toEqual(['codex', 'claude', 'uncategorized'])
    expect(groups[0]!.instances.map((item) => item.instanceId)).toEqual(['i1', 'i2'])
    expect(groups[0]!.instances[0]!.groups[0]!.rules.map((item) => item.id)).toEqual(['a'])
  })

  it('已删除的规则不进入展示分组', () => {
    const groups = groupRules([rule({ id: 'gone', deleted: true })], categoryOf)
    expect(groups).toEqual([])
  })

  it('任一/全部匹配方式与测试测项都有可读文案', () => {
    expect(matchModeCopy('any')).toBe('任一标签')
    expect(matchModeCopy('all')).toBe('全部标签')
    expect(checkCopy('availability')).toBe('可用性')
    expect(checkCopy('image')).toContain('不适用')
  })

  it('后端原因码有中文说明，未知码原样保留，不猜语义', () => {
    expect(reasonLabel('site_uncollected')).toBe('站点未收录')
    expect(reasonLabel('multiplier_exceeded')).toBe('超出倍率上限')
    expect(reasonLabel('target_conflict')).toBe('目标冲突')
    expect(reasonLabel('brand_new_code')).toBe('brand_new_code')
    expect(reasonList(['quote_stale', 'multiplier_exceeded'])).toBe('报价已过期、超出倍率上限')
  })

  it('倍率缺项显示未记录，不用 0 顶替', () => {
    expect(formatSnapshot(null)).toBe('未记录')
    expect(formatSnapshot('0.20')).toBe('0.20×')
    expect(formatMaxMultiplier('0.30')).toBe('0.30×')
    expect(formatMaxMultiplier('')).toBe('未设置')
  })

  it('达标状态明确写模拟测试并等待管理员确认', () => {
    expect(jobStatusCopy('passed_pending_confirmation').text).toBe('模拟测试达标 · 待管理员确认')
    expect(jobStatusCopy('blocked').text).toBe('已阻止')
  })
})

describe('useIntake：预览只读与队列筛选', () => {
  it('预览只调用 previewRule，不发写请求', async () => {
    const api = apiWithDefaults()
    const intake = useIntake({ api: asApi(api), autoLoad: false })
    void intake.reload()
    await flushPromises()

    await intake.openPreview('r1')
    await flushPromises()

    expect(api.previewRule).toHaveBeenCalledWith('r1', { page: 1, limit: 25 }, expect.anything())
    expect(api.updateRule).not.toHaveBeenCalled()
    expect(api.enqueueRule).not.toHaveBeenCalled()
    expect(intake.preview.value.phase).toBe('ready')
  })

  it('队列筛选（规则/站点/状态/来源）逐项交给服务端，页码重置为 1', async () => {
    const api = apiWithDefaults()
    const intake = useIntake({ api: asApi(api), autoLoad: false })
    void intake.reload()
    await flushPromises()

    intake.setRuleFilter('r1')
    await flushPromises()
    expect(api.fetchJobs.mock.calls.at(-1)![0]).toMatchObject({ rule_id: 'r1', page: 1 })

    intake.setSiteFilter('s1')
    await flushPromises()
    expect(api.fetchJobs.mock.calls.at(-1)![0]).toMatchObject({ rule_id: 'r1', site_id: 's1', page: 1 })

    intake.setStatusFilter('failed')
    await flushPromises()
    expect(api.fetchJobs.mock.calls.at(-1)![0]).toMatchObject({ status: 'failed', page: 1 })

    intake.setSourceFilter('manual')
    await flushPromises()
    expect(api.fetchJobs.mock.calls.at(-1)![0]).toMatchObject({ source: 'manual', page: 1 })

    intake.clearQueueFilters()
    await flushPromises()
    expect(api.fetchJobs.mock.calls.at(-1)![0]).toMatchObject({
      rule_id: undefined,
      site_id: undefined,
      status: 'all',
      source: 'all',
      page: 1,
    })
  })

  it('用途筛选不触发任何网络请求', async () => {
    const api = apiWithDefaults()
    const intake = useIntake({ api: asApi(api), autoLoad: false, categoryOf })
    void intake.reload()
    await flushPromises()
    const calls = api.fetchRules.mock.calls.length + api.fetchJobs.mock.calls.length

    intake.setPurpose('codex')

    expect(intake.view.value.purposeKey).toBe('codex')
    expect(api.fetchRules.mock.calls.length + api.fetchJobs.mock.calls.length).toBe(calls)
  })

  it('展开单模型任务不重新载入队列；再次展开复用已载入详情', async () => {
    const api = apiWithDefaults()
    const intake = useIntake({ api: asApi(api), autoLoad: false })
    void intake.reload()
    await flushPromises()
    const listCalls = api.fetchJobs.mock.calls.length

    await intake.loadJob('j1')
    await flushPromises()
    await intake.loadJob('j1')
    await flushPromises()

    expect(api.fetchJob).toHaveBeenCalledTimes(2)
    expect(api.fetchJobs.mock.calls.length).toBe(listCalls)
    expect(intake.jobDetail.value.j1?.id).toBe('j1')
  })

  it('单个任务详情失败不影响队列，记录错误供展开行重试', async () => {
    const api = apiWithDefaults()
    api.fetchJob.mockRejectedValue(new IntakeApiError('timeout'))
    const intake = useIntake({ api: asApi(api), autoLoad: false })
    void intake.reload()
    await flushPromises()

    await intake.loadJob('j1')
    await flushPromises()

    expect(intake.jobs.value.phase).toBe('ready')
    expect(intake.detailError.value).toBeInstanceOf(IntakeApiError)
  })
})

describe('useIntake：写操作与版本冲突', () => {
  it('新建规则不传 enabled，成功提示说明默认停用', async () => {
    const api = apiWithDefaults()
    const intake = useIntake({ api: asApi(api), autoLoad: false })
    void intake.reload()
    await flushPromises()

    const result = await intake.createRule({
      name: '新规则',
      tag_keys: ['codex_plus'],
      match_mode: 'any',
      allow_suggested_tags: false,
      max_multiplier: '0.30',
      plan: { ...plan(), checks: ['availability'] },
      target: { instance_id: 'demo', group_id: null },
    })

    expect(result.ok).toBe(true)
    expect(api.createRule).toHaveBeenCalled()
    expect(intake.notice.value?.text).toContain('默认停用')
  })

  it('保存规则携带 expected_version 与完整规则体', async () => {
    const api = apiWithDefaults()
    const intake = useIntake({ api: asApi(api), autoLoad: false })
    void intake.reload()
    await flushPromises()

    await intake.saveRule('r1', 4, {
      name: '改名',
      tag_keys: ['codex_plus', 'codex_quality'],
      match_mode: 'all',
      allow_suggested_tags: true,
      max_multiplier: '0.25',
      plan: { ...plan(), checks: ['availability'] },
      target: { instance_id: 'demo-instance', group_id: 'g-plus' },
      enabled: true,
    })

    const [id, payload] = api.updateRule.mock.calls[0]!
    expect(id).toBe('r1')
    expect(payload).toMatchObject({
      expected_version: 4,
      rule: { match_mode: 'all', max_multiplier: '0.25', enabled: true },
    })
  })

  it('409 提示规则版本已变化，不当作成功', async () => {
    const api = apiWithDefaults()
    api.updateRule.mockRejectedValue(new IntakeApiError('conflict', 409))
    const intake = useIntake({ api: asApi(api), autoLoad: false })
    void intake.reload()
    await flushPromises()

    const result = await intake.toggleRule(rule())

    expect(result.ok).toBe(false)
    expect(intake.notice.value?.tone).toBe('error')
    expect(intake.notice.value?.text).toContain('规则版本已变化')
  })

  it('启停只改变 enabled，其余匹配条件原样回传', async () => {
    const api = apiWithDefaults()
    const intake = useIntake({ api: asApi(api), autoLoad: false })
    void intake.reload()
    await flushPromises()

    await intake.toggleRule(rule({ enabled: true }))

    const payload = api.updateRule.mock.calls[0]![1]
    expect(payload.rule).toMatchObject({
      tag_keys: ['codex_plus'],
      match_mode: 'any',
      max_multiplier: '0.30',
      plan: { key: 'm1_simulation', version: 1 },
      target: { instance_id: 'demo-instance', group_id: 'g-plus' },
      enabled: false,
    })
    expect(payload.expected_version).toBe(4)
  })

  function execution(id: string, overrides: Record<string, unknown> = {}) {
    return {
      id,
      rule_id: 'r1',
      rule_version: 4,
      status: 'queued',
      total: 10,
      processed: 0,
      created: 0,
      reused: 0,
      excluded: 0,
      reasons: [],
      attempts: 0,
      created_at: '2026-12-03T00:00:00Z',
      updated_at: '2026-12-03T00:00:00Z',
      ...overrides,
    }
  }

  function itemsPage(page: number, lineId: string) {
    return {
      items: [
        {
          line_id: lineId,
          outcome: 'created' as const,
          job_id: `j-${lineId}`,
          created: true,
          reasons: [],
          conflicts: [],
        },
      ],
      total: 50,
      page,
      limit: 25,
    }
  }

  it('入队带规则版本与请求键，返回 202 执行进度并开始轮询', async () => {
    const api = apiWithDefaults()
    api.enqueueRule.mockResolvedValue({ execution: execution('e1'), replayed: false })
    api.fetchExecution.mockResolvedValue(execution('e1', { status: 'completed', processed: 10 }))
    api.fetchExecutionItems.mockResolvedValue(itemsPage(1, 'l1'))
    const intake = useIntake({ api: asApi(api), autoLoad: false, pollIntervalMs: 1 })
    void intake.reload()
    await flushPromises()

    const result = await intake.sendEnqueue(rule())
    await flushPromises()

    expect(result.ok).toBe(true)
    const key = (api.enqueueRule.mock.calls[0] as unknown[])[2]
    expect(api.enqueueRule).toHaveBeenCalledWith('r1', 4, key)
    expect(intake.enqueueAttempt.value).toMatchObject({ phase: 'accepted', requestKey: key })
    expect(intake.execution.value?.execution.id).toBe('e1')
    expect(intake.notice.value?.text).toContain('不代表模型通过')
    expect(api.fetchExecutionItems).toHaveBeenCalled()
    intake.stop()
  })

  it('丢回执后默认提示暂未收到回执，查询重放使用同一请求键', async () => {
    const api = apiWithDefaults()
    api.enqueueRule
      .mockRejectedValueOnce(new IntakeApiError('network'))
      .mockResolvedValueOnce({ execution: execution('e1'), replayed: true })
    api.fetchExecutionItems.mockResolvedValue(itemsPage(1, 'l1'))
    const intake = useIntake({ api: asApi(api), autoLoad: false, pollIntervalMs: 1 })
    void intake.reload()
    await flushPromises()

    const first = await intake.sendEnqueue(rule())
    expect(first.ok).toBe(false)
    expect(intake.enqueueAttempt.value?.phase).toBe('unknown')
    expect(intake.notice.value?.text).toContain('暂未收到入队回执')
    expect(intake.notice.value?.text).not.toContain('未创建执行')
    const firstKey = (api.enqueueRule.mock.calls[0] as unknown[])[2]

    const replayed = await intake.replayEnqueue(rule())
    await flushPromises()

    expect(replayed.ok).toBe(true)
    expect(api.enqueueRule).toHaveBeenCalledTimes(2)
    expect((api.enqueueRule.mock.calls[1] as unknown[])[2]).toBe(firstKey)
    expect(intake.enqueueAttempt.value?.requestKey).toBe(firstKey)
    expect(intake.notice.value?.text).toContain('历史执行的回执')
    expect(intake.notice.value?.text).toContain('不代表重新复核')
    intake.stop()
  })

  it('关闭后重开同一操作仍复用原请求键', async () => {
    const api = apiWithDefaults()
    api.enqueueRule.mockRejectedValue(new IntakeApiError('timeout'))
    const intake = useIntake({ api: asApi(api), autoLoad: false, pollIntervalMs: 1 })
    void intake.reload()
    await flushPromises()

    await intake.sendEnqueue(rule())
    const firstKey = (api.enqueueRule.mock.calls[0] as unknown[])[2]
    // 关闭对话框不丢弃“结果暂不明”的回执；再次确认仍是同一个键。
    await intake.sendEnqueue(rule())

    expect(api.enqueueRule).toHaveBeenCalledTimes(2)
    expect((api.enqueueRule.mock.calls[1] as unknown[])[2]).toBe(firstKey)
    expect(intake.enqueueAttempt.value?.phase).toBe('unknown')
    intake.stop()
  })

  it('暂停后换新键重放会重新复核，旧回执被丢弃', async () => {
    const api = apiWithDefaults()
    api.enqueueRule
      .mockRejectedValueOnce(new IntakeApiError('network'))
      .mockResolvedValueOnce({ execution: execution('e2'), replayed: false })
    api.fetchExecutionItems.mockResolvedValue(itemsPage(1, 'l1'))
    const intake = useIntake({ api: asApi(api), autoLoad: false, pollIntervalMs: 1 })
    void intake.reload()
    await flushPromises()

    await intake.sendEnqueue(rule())
    const oldKey = (api.enqueueRule.mock.calls[0] as unknown[])[2]
    const result = await intake.startNewReview(rule())
    await flushPromises()

    expect(result.ok).toBe(true)
    const newKey = (api.enqueueRule.mock.calls[1] as unknown[])[2]
    expect(newKey).not.toBe(oldKey)
    expect(intake.enqueueAttempt.value?.requestKey).toBe(newKey)
    intake.stop()
  })

  it('403/409 的确定拒绝不误报成功，也不创建执行', async () => {
    for (const error of [
      new IntakeApiError('forbidden', 403),
      new IntakeApiError('conflict', 409),
    ]) {
      const api = apiWithDefaults()
      api.enqueueRule.mockRejectedValue(error)
      const intake = useIntake({ api: asApi(api), autoLoad: false, pollIntervalMs: 1 })
      void intake.reload()
      await flushPromises()

      await intake.sendEnqueue(rule())

      expect(intake.enqueueAttempt.value?.phase).toBe('rejected')
      expect(intake.execution.value).toBeNull()
      expect(intake.notice.value?.tone).toBe('error')
      expect(intake.notice.value?.text).not.toContain('已创建执行')
      intake.stop()
    }
  })

  it('进行中的同一操作被重复激活时只发一个请求', async () => {
    const api = apiWithDefaults()
    let resolve!: (value: unknown) => void
    api.enqueueRule.mockReturnValue(new Promise((r) => {
      resolve = r
    }))
    api.fetchExecutionItems.mockResolvedValue(itemsPage(1, 'l1'))
    const intake = useIntake({ api: asApi(api), autoLoad: false, pollIntervalMs: 1 })
    void intake.reload()
    await flushPromises()

    const first = intake.sendEnqueue(rule())
    const second = await intake.sendEnqueue(rule())

    expect(second.ok).toBe(false)
    expect(api.enqueueRule).toHaveBeenCalledTimes(1)
    resolve({ execution: execution('e1'), replayed: false })
    await first
    intake.stop()
  })

  it('轮询刷新当前选中的第二页，不回到第一页', async () => {
    const api = apiWithDefaults()
    api.enqueueRule.mockResolvedValue({ execution: execution('e1', { status: 'running' }), replayed: false })
    // 服务端回显请求的页码；用回显的 page 1 覆盖会让“保留当前页”失效。
    api.fetchExecutionItems.mockImplementation((_id, query) =>
      Promise.resolve(itemsPage((query as { page: number }).page, 'l1')),
    )
    api.fetchExecution.mockResolvedValue(execution('e1', { status: 'running' }))
    const intake = useIntake({ api: asApi(api), autoLoad: false, pollIntervalMs: 1 })
    void intake.reload()
    await flushPromises()

    await intake.sendEnqueue(rule())
    await flushPromises()
    // 先暂停，避免 1ms 轮询与选页竞争；选定第二页后立即恢复。
    intake.pauseExecutionPolling()
    await intake.setExecutionPage('e1', 2)
    await flushPromises()
    api.fetchExecutionItems.mockClear()

    intake.resumeExecutionPolling()
    await flushPromises()

    expect(api.fetchExecutionItems.mock.calls.length).toBeGreaterThan(0)
    for (const call of api.fetchExecutionItems.mock.calls) {
      expect((call[1] as { page: number }).page).toBe(2)
    }
    intake.stop()
  })

  it('两次乱序的明细响应只有最新一次生效', async () => {
    const api = apiWithDefaults()
    api.enqueueRule.mockResolvedValue({ execution: execution('e1', { status: 'running' }), replayed: false })
    api.fetchExecutionItems.mockResolvedValue(itemsPage(1, 'first'))
    let resolvePage2!: (value: unknown) => void
    let resolvePage1!: (value: unknown) => void
    const intake = useIntake({ api: asApi(api), autoLoad: false, pollIntervalMs: 1 })
    void intake.reload()
    await flushPromises()
    await intake.sendEnqueue(rule())
    await flushPromises()

    api.fetchExecutionItems
      .mockReturnValueOnce(new Promise((r) => { resolvePage2 = r }))
      .mockReturnValueOnce(new Promise((r) => { resolvePage1 = r }))
    // 依次请求第 2 页、再请求第 1 页。
    void intake.setExecutionPage('e1', 2)
    await flushPromises()
    void intake.setExecutionPage('e1', 1)
    await flushPromises()

    resolvePage1(itemsPage(1, 'latest'))
    await flushPromises()
    resolvePage2(itemsPage(2, 'stale'))
    await flushPromises()

    expect(intake.execution.value?.items.page).toBe(1)
    expect(intake.execution.value?.items.items[0]?.line_id).toBe('latest')
    intake.stop()
  })

  it('明细错误后同页重试确实再次发请求', async () => {
    const api = apiWithDefaults()
    api.enqueueRule.mockResolvedValue({ execution: execution('e1', { status: 'running' }), replayed: false })
    api.fetchExecutionItems
      .mockResolvedValueOnce(itemsPage(1, 'l1'))
      .mockRejectedValueOnce(new IntakeApiError('network'))
      .mockResolvedValueOnce(itemsPage(1, 'l1'))
    const intake = useIntake({ api: asApi(api), autoLoad: false, pollIntervalMs: 1 })
    void intake.reload()
    await flushPromises()
    await intake.sendEnqueue(rule())
    await flushPromises()

    // 让明细进入错误态。
    await intake.setExecutionPage('e1', 2)
    await flushPromises()
    expect(intake.execution.value?.items.phase).toBe('error')
    const calls = api.fetchExecutionItems.mock.calls.length

    intake.retryExecutionItems()
    await flushPromises()

    expect(api.fetchExecutionItems.mock.calls.length).toBe(calls + 1)
    expect((api.fetchExecutionItems.mock.calls.at(-1)![1] as { page: number }).page).toBe(2)
    expect(intake.execution.value?.items.phase).toBe('ready')
    intake.stop()
  })

  it('停止只暂停客户端刷新，保留内容；恢复后继续当前页', async () => {
    const api = apiWithDefaults()
    api.enqueueRule.mockResolvedValue({ execution: execution('e1', { status: 'running' }), replayed: false })
    api.fetchExecutionItems.mockResolvedValue(itemsPage(2, 'l2'))
    api.fetchExecution.mockResolvedValue(execution('e1', { status: 'running' }))
    const intake = useIntake({ api: asApi(api), autoLoad: false, pollIntervalMs: 1 })
    void intake.reload()
    await flushPromises()
    await intake.sendEnqueue(rule())
    await flushPromises()
    await intake.setExecutionPage('e1', 2)
    await flushPromises()

    intake.pauseExecutionPolling()
    const calls = api.fetchExecution.mock.calls.length
    const items = intake.execution.value?.items.items
    await new Promise((resolve) => setTimeout(resolve, 20))

    expect(api.fetchExecution.mock.calls.length).toBe(calls)
    expect(intake.execution.value).not.toBeNull()
    expect(intake.execution.value?.polling).toBe(false)
    expect(intake.execution.value?.items.items).toEqual(items)

    api.fetchExecutionItems.mockClear()
    intake.resumeExecutionPolling()
    await flushPromises()
    expect(api.fetchExecution).toHaveBeenCalled()
    expect((api.fetchExecutionItems.mock.calls.at(-1)![1] as { page: number }).page).toBe(2)
    intake.stop()
  })

  it('关闭执行进度清空视图并停止刷新', async () => {
    const api = apiWithDefaults()
    api.enqueueRule.mockResolvedValue({ execution: execution('e1', { status: 'running' }), replayed: false })
    api.fetchExecutionItems.mockResolvedValue(itemsPage(1, 'l1'))
    const intake = useIntake({ api: asApi(api), autoLoad: false, pollIntervalMs: 5 })
    void intake.reload()
    await flushPromises()
    await intake.sendEnqueue(rule())

    intake.closeExecution()
    const calls = api.fetchExecution.mock.calls.length
    await new Promise((resolve) => setTimeout(resolve, 20))

    expect(intake.execution.value).toBeNull()
    expect(api.fetchExecution.mock.calls.length).toBe(calls)
    intake.stop()
  })

  it('会话结束（stop）后，晚到的明细响应不能还原旧会话的执行', async () => {
    const api = apiWithDefaults()
    api.enqueueRule.mockResolvedValue({ execution: execution('e1', { status: 'running' }), replayed: false })
    let resolveItems!: (value: unknown) => void
    api.fetchExecutionItems.mockReturnValue(new Promise((r) => {
      resolveItems = r
    }))
    const intake = useIntake({ api: asApi(api), autoLoad: false, pollIntervalMs: 60_000 })
    void intake.reload()
    await flushPromises()
    await intake.sendEnqueue(rule())
    expect(intake.execution.value?.execution.id).toBe('e1')

    intake.stop()
    resolveItems(itemsPage(1, 'stale'))
    await flushPromises()

    // 明细仍停在加载中：旧响应没有写入。
    expect(intake.execution.value?.items.phase).toBe('loading')
    expect(intake.execution.value?.items.items).toEqual([])
    expect(intake.execution.value?.polling).toBe(false)
  })

  it('入队请求在途时会话结束（stop），晚到的 202 不写入旧会话也不安排轮询', async () => {
    const api = apiWithDefaults()
    let resolve!: (value: unknown) => void
    api.enqueueRule.mockReturnValue(new Promise((r) => {
      resolve = r
    }))
    const intake = useIntake({ api: asApi(api), autoLoad: false, pollIntervalMs: 60_000 })
    void intake.reload()
    await flushPromises()

    const pending = intake.sendEnqueue(rule())
    intake.stop()
    resolve({ execution: execution('e1'), replayed: false })
    const result = await pending

    expect(result.ok).toBe(false)
    expect(intake.execution.value).toBeNull()
  })

  it('卸载后明细请求不再写回状态', async () => {
    const api = apiWithDefaults()
    api.enqueueRule.mockResolvedValue({ execution: execution('e1', { status: 'running' }), replayed: false })
    let resolveItems!: (value: unknown) => void
    api.fetchExecutionItems.mockReturnValue(new Promise((r) => {
      resolveItems = r
    }))
    const intake = useIntake({ api: asApi(api), autoLoad: false, pollIntervalMs: 60_000 })
    void intake.reload()
    await flushPromises()
    await intake.sendEnqueue(rule())

    intake.stop()
    resolveItems(itemsPage(1, 'late'))
    await flushPromises()

    expect(intake.execution.value?.items.phase).toBe('loading')
    expect(intake.execution.value?.items.items).toEqual([])
  })
})

describe('useIntake：手动选模共用资格口径', () => {
  it('资格检查使用同一后端入口并带上倍率上限', async () => {
    const api = apiWithDefaults()
    api.fetchLineEligibility.mockResolvedValue({
      eligible: false,
      reasons: ['site_uncollected'],
      effective_multiplier: null,
    })
    const intake = useIntake({ api: asApi(api), autoLoad: false })
    void intake.reload()
    await flushPromises()

    const result = await intake.checkEligibility('l1', 'GPT-5', '0.30')

    expect(api.fetchLineEligibility).toHaveBeenCalledWith('l1', '0.30', expect.anything())
    expect(result.ok).toBe(true)
    if (!result.ok) throw new Error('资格结果应当返回')
    expect(result.value.eligible).toBe(false)
    expect(result.value.reasons).toEqual(['site_uncollected'])
    expect(api.createManualJobs).not.toHaveBeenCalled()
  })

  it('手动入队按线路、上限与完整方案提交', async () => {
    const api = apiWithDefaults()
    api.createManualJobs.mockResolvedValue({
      items: [{ job: job({ source: 'manual' }), created: true }],
      excluded: [],
    })
    const intake = useIntake({ api: asApi(api), autoLoad: false })
    void intake.reload()
    await flushPromises()

    await intake.createManualJobs(['l1'], '0.30', { ...plan(), checks: ['availability'] })

    expect(api.createManualJobs).toHaveBeenCalledWith(
      {
        line_ids: ['l1'],
        max_multiplier: '0.30',
        plan: expect.objectContaining({ key: 'm1_simulation', rounds: 3 }),
      },
    )
    expect(intake.notice.value?.tone).toBe('success')
  })
})
