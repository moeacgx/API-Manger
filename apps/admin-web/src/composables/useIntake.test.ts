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

const TOKEN = 'page-memory-token'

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
  it('无令牌时只提示需要令牌，不发任何请求', () => {
    const api = apiWithDefaults()
    const intake = useIntake({ api: asApi(api) })

    expect(intake.hasToken.value).toBe(false)
    expect(intake.rules.value.phase).toBe('needs_token')
    expect(api.fetchRules).not.toHaveBeenCalled()
    expect(api.fetchJobs).not.toHaveBeenCalled()
  })

  it('载入令牌后同时取规则与队列，令牌去掉首尾空白', async () => {
    const api = apiWithDefaults()
    const intake = useIntake({ api: asApi(api) })

    intake.setToken(`  ${TOKEN}  `)
    await flushPromises()

    expect(intake.token.value).toBe(TOKEN)
    expect(api.fetchRules).toHaveBeenCalledWith(TOKEN, expect.anything())
    expect(api.fetchJobs).toHaveBeenCalledTimes(1)
    expect(intake.rules.value.phase).toBe('ready')
    expect(intake.jobs.value.phase).toBe('ready')
  })

  it('空结果保持 ready 与空列表，不伪造任务', async () => {
    const api = apiWithDefaults()
    api.fetchRules.mockResolvedValue({ items: [] })
    api.fetchJobs.mockResolvedValue(page<IntakeJob>([]))
    const intake = useIntake({ api: asApi(api) })
    intake.setToken(TOKEN)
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
    const intake = useIntake({ api: asApi(api) })
    intake.setToken(TOKEN)
    await flushPromises()

    expect(intake.rules.value.phase).toBe('error')
    expect((intake.rules.value.error as IntakeApiError).kind).toBe('unauthorized')
    expect(intake.jobs.value.phase).toBe('error')
    expect(intake.jobs.value.items).toEqual([])
  })

  it('清除令牌后回到需要令牌状态，并丢弃缓存的任务详情', async () => {
    const api = apiWithDefaults()
    const intake = useIntake({ api: asApi(api) })
    intake.setToken(TOKEN)
    await flushPromises()
    await intake.loadJob('j1')
    await flushPromises()
    expect(intake.jobDetail.value.j1).toBeDefined()

    intake.clearToken()

    expect(intake.hasToken.value).toBe(false)
    expect(intake.rules.value.phase).toBe('needs_token')
    expect(intake.jobDetail.value).toEqual({})
  })
})

describe('useIntake：规则分组、匹配方式与原因说明', () => {
  it('规则按用途分类、再按目标实例分组；用途取自标签类别', () => {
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
    expect(groups[0]!.targets.map((item) => item.instanceId)).toEqual(['i1', 'i2'])
    expect(groups[0]!.targets[0]!.rules.map((item) => item.id)).toEqual(['a'])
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
    const intake = useIntake({ api: asApi(api) })
    intake.setToken(TOKEN)
    await flushPromises()

    await intake.openPreview('r1')
    await flushPromises()

    expect(api.previewRule).toHaveBeenCalledWith('r1', TOKEN, expect.anything())
    expect(api.updateRule).not.toHaveBeenCalled()
    expect(api.enqueueRule).not.toHaveBeenCalled()
    expect(intake.preview.value.phase).toBe('ready')
  })

  it('队列筛选（规则/站点/状态/来源）逐项交给服务端，页码重置为 1', async () => {
    const api = apiWithDefaults()
    const intake = useIntake({ api: asApi(api) })
    intake.setToken(TOKEN)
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
    const intake = useIntake({ api: asApi(api), categoryOf })
    intake.setToken(TOKEN)
    await flushPromises()
    const calls = api.fetchRules.mock.calls.length + api.fetchJobs.mock.calls.length

    intake.setPurpose('codex')

    expect(intake.view.value.purposeKey).toBe('codex')
    expect(api.fetchRules.mock.calls.length + api.fetchJobs.mock.calls.length).toBe(calls)
  })

  it('展开单模型任务不重新载入队列；再次展开复用已载入详情', async () => {
    const api = apiWithDefaults()
    const intake = useIntake({ api: asApi(api) })
    intake.setToken(TOKEN)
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
    const intake = useIntake({ api: asApi(api) })
    intake.setToken(TOKEN)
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
    const intake = useIntake({ api: asApi(api) })
    intake.setToken(TOKEN)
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
    const intake = useIntake({ api: asApi(api) })
    intake.setToken(TOKEN)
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
    const intake = useIntake({ api: asApi(api) })
    intake.setToken(TOKEN)
    await flushPromises()

    const result = await intake.toggleRule(rule())

    expect(result.ok).toBe(false)
    expect(intake.notice.value?.tone).toBe('error')
    expect(intake.notice.value?.text).toContain('规则版本已变化')
  })

  it('启停只改变 enabled，其余匹配条件原样回传', async () => {
    const api = apiWithDefaults()
    const intake = useIntake({ api: asApi(api) })
    intake.setToken(TOKEN)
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

  it('入队带规则当前版本；重复提交只说明已跳过，不新建', async () => {
    const api = apiWithDefaults()
    api.enqueueRule.mockResolvedValue({
      items: [{ job: job(), created: false }],
      excluded: [],
    })
    const intake = useIntake({ api: asApi(api) })
    intake.setToken(TOKEN)
    await flushPromises()

    const result = await intake.enqueueRule(rule())

    expect(api.enqueueRule).toHaveBeenCalledWith('r1', 4, TOKEN)
    expect(result.ok).toBe(true)
    expect(intake.notice.value?.tone).toBe('warning')
    expect(intake.notice.value?.text).toContain('已跳过重复提交')
  })

  it('入队被排除的线路只提示未入队，不改写为成功', async () => {
    const api = apiWithDefaults()
    api.enqueueRule.mockResolvedValue({
      items: [{ job: job(), created: true }],
      excluded: [{ line_id: 'l2', reasons: ['multiplier_exceeded'], conflicts: [] }],
    })
    const intake = useIntake({ api: asApi(api) })
    intake.setToken(TOKEN)
    await flushPromises()

    await intake.enqueueRule(rule())

    expect(intake.notice.value?.tone).toBe('warning')
    expect(intake.notice.value?.text).toContain('1 条未通过执行前复核')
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
    const intake = useIntake({ api: asApi(api) })
    intake.setToken(TOKEN)
    await flushPromises()

    const result = await intake.checkEligibility('l1', 'GPT-5', '0.30')

    expect(api.fetchLineEligibility).toHaveBeenCalledWith('l1', '0.30', TOKEN, expect.anything())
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
    const intake = useIntake({ api: asApi(api) })
    intake.setToken(TOKEN)
    await flushPromises()

    await intake.createManualJobs(['l1'], '0.30', { ...plan(), checks: ['availability'] })

    expect(api.createManualJobs).toHaveBeenCalledWith(
      {
        line_ids: ['l1'],
        max_multiplier: '0.30',
        plan: expect.objectContaining({ key: 'm1_simulation', rounds: 3 }),
      },
      TOKEN,
    )
    expect(intake.notice.value?.tone).toBe('success')
  })
})
