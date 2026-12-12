import { flushPromises, mount } from '@vue/test-utils'
import { describe, expect, it, vi } from 'vitest'
import type { Execution, IntakeApi, IntakeJob, IntakeRule, PageResult, RulePreview } from '@/api/intake'
import { IntakeApiError } from '@/api/intake'
import IntakeExecutionPanel from '@/components/intake/IntakeExecutionPanel.vue'
import IntakePage from '@/components/intake/IntakePage.vue'
import IntakeQueueTable from '@/components/intake/IntakeQueueTable.vue'
import JobRounds from '@/components/intake/JobRounds.vue'
import type { ExecutionView } from '@/composables/useIntake'

// 组件级测试桩：数据只用于断言界面如何呈现后端结果。
// 页面本身没有任何内置示例数据，所有内容都来自注入的 API。

const PLAN = {
  key: 'm1_simulation',
  version: 1,
  executor: 'deterministic_simulation',
  rounds: 3,
  checks: ['availability', 'text_authenticity'] as IntakeRule['plan']['checks'],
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
    plan: { ...PLAN },
    target: { instance_id: 'demo-instance', group_id: 'g-plus' },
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
    candidate: {
      line_id: 'l1',
      site_id: 's1',
      group_id: 'g1',
      model_key: 'simulation/pass',
      model_name: 'GPT-5',
      site_name: 'DragonAPI',
      group_name: 'Plus',
    },
    max_multiplier: '0.30',
    effective_multiplier: '0.20',
    plan: { ...PLAN },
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

function page<T>(items: T[]): PageResult<T> {
  return { items, total: items.length, page: 1, limit: 25 }
}

function makeApi(overrides: Partial<Record<keyof IntakeApi, ReturnType<typeof vi.fn>>> = {}) {
  return {
    fetchRules: vi.fn().mockResolvedValue({ items: [rule()] }),
    fetchRule: vi.fn(),
    createRule: vi.fn(),
    updateRule: vi.fn(),
    deleteRule: vi.fn(),
    previewRule: vi.fn(),
    enqueueRule: vi.fn(),
    fetchExecution: vi.fn(),
    fetchExecutionItems: vi.fn(),
    createManualJobs: vi.fn(),
    fetchJobs: vi.fn().mockResolvedValue(page([job()])),
    fetchJob: vi.fn().mockResolvedValue(job()),
    fetchLineEligibility: vi.fn(),
    ...overrides,
  }
}

function asApi(api: ReturnType<typeof makeApi>): IntakeApi {
  return api as unknown as IntakeApi
}

describe('IntakePage：规则分组与显示范围', () => {
  it('执行边界默认藏在帮助入口：标题下只留一句，细则点开才显示', async () => {
    const wrapper = mount(IntakePage, { props: { api: asApi(makeApi()) }, attachTo: document.body })
    await flushPromises()

    // 默认不显示解释段落，只留一条边界短句。
    expect(wrapper.text()).toContain('当前只有模拟执行器，不会自动绑定或同步')
    expect(wrapper.text()).not.toContain('模拟测试达标 · 待管理员确认')

    const help = wrapper.get('button[aria-label="入库口径与执行边界：说明"]')
    expect(help.attributes('aria-expanded')).toBe('false')
    await help.trigger('click')
    await new Promise((resolve) => setTimeout(resolve, 0))
    const panel = document.body.querySelector('[role="dialog"]')!
    expect(panel.textContent).toContain('模拟测试达标 · 待管理员确认')
    expect(panel.textContent).toContain('入队和执行前会复核资格与目标冲突')
    wrapper.unmount()
    document.body.innerHTML = ''
  })

  it('页名只由外壳标题承担：页内不再重复“渠道入库”大标题', async () => {
    const wrapper = mount(IntakePage, { props: { api: asApi(makeApi()) }, attachTo: document.body })
    await flushPromises()

    const headings = wrapper.findAll('h1, h2').map((node) => node.text().trim())
    expect(headings).not.toContain('渠道入库')
    // 视图切换仍是页签，不靠重复页名来定位。
    const tabs = wrapper.findAll('[role="tab"]').map((node) => node.text().trim())
    expect(tabs.some((label) => label.includes('规则与预览'))).toBe(true)
    // 说明仍在，只是收进帮助入口。
    await wrapper.get('button[aria-label="入库口径与执行边界：说明"]').trigger('click')
    await new Promise((resolve) => setTimeout(resolve, 0))
    expect(document.body.textContent).toContain('规则按用途分类，再按目标实例浏览')
    wrapper.unmount()
    document.body.innerHTML = ''
  })

  it('规则按用途分类、再按目标实例分组，并标注任一/全部匹配', async () => {
    const api = makeApi({
      fetchRules: vi.fn().mockResolvedValue({
        items: [
          rule(),
          rule({
            id: 'r2',
            name: 'Claude 入库',
            tag_keys: ['claude_max'],
            match_mode: 'all',
            enabled: false,
            target: { instance_id: 'backup-instance', group_id: null },
          }),
        ],
      }),
    })
    // 用途分类由目录标签提供；这里给出同样的映射，避免依赖真实目录请求。
    const wrapper = mount(IntakePage, { props: { api: asApi(api) } })
    await flushPromises()

    const text = wrapper.text()
    expect(text).toContain('Codex Plus 入库')
    expect(text).toContain('Claude 入库')
    expect(text).toContain('目标实例 demo-instance')
    expect(text).toContain('目标实例 backup-instance')
    expect(text).toContain('任一标签')
    expect(text).toContain('全部标签')
    expect(text).toContain('v4')
    expect(text).toContain('实例内全部目标分组')
    wrapper.unmount()
  })

  it('用途筛选只改变显示：不发写请求，也不重新请求规则', async () => {
    const api = makeApi({
      fetchRules: vi.fn().mockResolvedValue({
        items: [
          rule(),
          rule({ id: 'r2', name: 'Claude 入库', tag_keys: ['claude_max'] }),
        ],
      }),
    })
    const wrapper = mount(IntakePage, { props: { api: asApi(api) } })
    await flushPromises()
    const fetchCalls = api.fetchRules.mock.calls.length
    const writeCalls =
      api.createRule.mock.calls.length + api.updateRule.mock.calls.length + api.enqueueRule.mock.calls.length

    // 没有目录标签时两条规则都归入未分类；点击该用途后仍显示全部，但不会触发写或重载。
    const chip = wrapper
      .findAll('button')
      .find((button) => button.text().includes('未分类') && button.attributes('aria-pressed') !== undefined)
    expect(chip).toBeTruthy()
    await chip!.trigger('click')
    await flushPromises()

    expect(api.fetchRules.mock.calls.length).toBe(fetchCalls)
    expect(
      api.createRule.mock.calls.length + api.updateRule.mock.calls.length + api.enqueueRule.mock.calls.length,
    ).toBe(writeCalls)
    wrapper.unmount()
  })

  it('规则列表为空时给出空状态，不伪造规则', async () => {
    const api = makeApi({ fetchRules: vi.fn().mockResolvedValue({ items: [] }) })
    const wrapper = mount(IntakePage, { props: { api: asApi(api) } })
    await flushPromises()

    expect(wrapper.text()).toContain('还没有入库规则')
    wrapper.unmount()
  })

  it('规则接口 401 时显示登录已失效，不显示空规则表', async () => {
    const api = makeApi({ fetchRules: vi.fn().mockRejectedValue(new IntakeApiError('unauthorized', 401)) })
    const wrapper = mount(IntakePage, { props: { api: asApi(api) } })
    await flushPromises()

    expect(wrapper.text()).toContain('登录已失效')
    expect(wrapper.findAll('tbody tr')).toHaveLength(0)
    wrapper.unmount()
  })

  it('停用规则的入队按钮禁用，避免误触', async () => {
    const api = makeApi({
      fetchRules: vi.fn().mockResolvedValue({ items: [rule({ enabled: false })] }),
    })
    const wrapper = mount(IntakePage, { props: { api: asApi(api) } })
    await flushPromises()

    const enqueue = wrapper.findAll('button').find((button) => button.text() === '入队')
    expect(enqueue?.attributes('disabled')).toBeDefined()
    wrapper.unmount()
  })
})

describe('IntakePage：预览拦截说明', () => {
  it('预览逐条列出可入队、命中但被拦截与未命中，并给出原因码', async () => {
    const items: RulePreview['items'] = [
      {
        candidate: {
          line_id: 'l1',
          site_id: 's1',
          group_id: 'g1',
          model_key: 'simulation/pass',
          model_name: 'GPT-5',
          site_name: 'DragonAPI',
          group_name: 'Plus',
        },
        matched: true,
        eligible: true,
        reasons: [],
        conflicts: [],
        effective_multiplier: '0.20',
        suggested_only: false,
      },
      {
        candidate: {
          line_id: 'l2',
          site_id: 's1',
          group_id: 'g1',
          model_key: 'simulation/fail',
          model_name: 'GPT-5 mini',
          site_name: 'DragonAPI',
          group_name: 'Plus',
        },
        matched: true,
        eligible: false,
        reasons: ['quote_unverified', 'multiplier_exceeded'],
        conflicts: [],
        effective_multiplier: null,
        suggested_only: false,
      },
      {
        candidate: {
          line_id: 'l3',
          site_id: 's2',
          group_id: 'g2',
          model_key: 'other',
          model_name: 'GPT-5 nano',
          site_name: 'StarGate',
          group_name: 'Basic',
        },
        matched: false,
        eligible: false,
        reasons: ['tags_not_matched'],
        conflicts: [],
        effective_multiplier: '0.18',
        suggested_only: false,
      },
    ]

    const api = makeApi({
      previewRule: vi.fn().mockResolvedValue({
        rule_id: 'r1',
        rule_version: 4,
        total: 3,
        page: 1,
        limit: 25,
        matched_groups: 1,
        eligible_models: 1,
        blocked_models: 2,
        simulated: true,
        items,
      } satisfies RulePreview),
    })
    const wrapper = mount(IntakePage, {
      props: { api: asApi(api) },
      attachTo: document.body,
    })
    await flushPromises()

    const previewButton = wrapper.findAll('button').find((button) => button.text() === '预览')
    expect(previewButton).toBeTruthy()
    await previewButton!.trigger('click')
    await flushPromises()

    // 对话框通过 Reka 的 portal 渲染到 body，不在组件根节点内。
    const text = document.body.textContent ?? ''
    expect(text).toContain('只读预览')
    expect(text).toContain('可入队')
    expect(text).toContain('命中但被拦截')
    expect(text).toContain('未命中')
    expect(text).toContain('报价待核对')
    expect(text).toContain('超出倍率上限')
    expect(text).toContain('标签未命中')
    expect(text).toContain('不可入队模型')
    wrapper.unmount()
  })

  it('预览无命中时明确说明没有命中任何模型线路', async () => {
    const api = makeApi({
      previewRule: vi.fn().mockResolvedValue({
        rule_id: 'r1',
        rule_version: 4,
        total: 0,
        page: 1,
        limit: 25,
        matched_groups: 0,
        eligible_models: 0,
        blocked_models: 0,
        simulated: true,
        items: [],
      } satisfies RulePreview),
    })
    const wrapper = mount(IntakePage, {
      props: { api: asApi(api) },
      attachTo: document.body,
    })
    await flushPromises()

    const previewButton = wrapper.findAll('button').find((button) => button.text() === '预览')
    await previewButton!.trigger('click')
    await flushPromises()

    expect(document.body.textContent ?? '').toContain('当前规则没有命中任何模型线路')
    wrapper.unmount()
  })

  it('预览失败时显示错误说明，不展示空结论', async () => {
    const api = makeApi({ previewRule: vi.fn().mockRejectedValue(new IntakeApiError('timeout')) })
    const wrapper = mount(IntakePage, {
      props: { api: asApi(api) },
      attachTo: document.body,
    })
    await flushPromises()

    await wrapper.findAll('button').find((button) => button.text() === '预览')!.trigger('click')
    await flushPromises()

    const text = document.body.textContent ?? ''
    expect(text).toContain('后端响应超时')
    expect(text).not.toContain('可入队模型')
    wrapper.unmount()
  })
})

describe('IntakeQueueTable：逐模型展示与状态', () => {
  const state = {
    phase: 'ready' as const,
    items: [
      job(),
      job({
        id: 'j-fail',
        status: 'failed',
        reasons: ['multiplier_exceeded'],
        candidate: {
          line_id: 'l2',
          site_id: 's1',
          group_id: 'g1',
          model_key: 'simulation/fail',
          model_name: 'GPT-5 mini',
          site_name: 'DragonAPI',
          group_name: 'Plus',
        },
      }),
    ],
    total: 2,
    page: 1,
    limit: 25,
    error: null,
  }

  it('同分组两个模型各占一行，不合并成一个结果', () => {
    const wrapper = mount(IntakeQueueTable, {
      props: {
        state,
        expandedId: null,
        details: {},
        detailLoadingId: null,
        detailError: null,
        hasFilters: false,
      },
    })

    expect(wrapper.findAll('[data-testid="queue-row"]')).toHaveLength(2)
    const text = wrapper.text()
    expect(text).toContain('GPT-5')
    expect(text).toContain('GPT-5 mini')
    // 达标徽章缩短为勾图标 + 短「待确认」，模拟属性单独一个短标。
    expect(text).toContain('待确认')
    expect(text).not.toContain('模拟测试达标 · 待管理员确认')
    expect(text).toContain('未通过')
    expect(text).toContain('超出倍率上限')
    expect(text).toContain('模拟')
    // 标识符与方案轮数收进这一行的说明入口，队列行不再重复铺开。
    expect(text).not.toContain('simulation/pass')
    expect(text).not.toContain('方案 v1')
    expect(text).toContain('已记录 3/3 轮')

    const badges = wrapper.findAll('[data-testid="queue-row"] [data-slot="badge"]')
    expect(badges.length).toBeGreaterThanOrEqual(2)
    expect(badges[0]!.find('svg').exists()).toBe(true)
    // 达标与未通过用不同图形，不只靠颜色区分。
    expect(badges[0]!.find('svg').html()).not.toBe(
      wrapper.findAll('[data-testid="queue-row"]')[1]!.find('[data-slot="badge"] svg').html(),
    )
    wrapper.unmount()
  })

  it('队列为空且无筛选时说明还没有入队记录', () => {
    const wrapper = mount(IntakeQueueTable, {
      props: {
        state: { phase: 'ready', items: [], total: 0, page: 1, limit: 25, error: null },
        expandedId: null,
        details: {},
        detailLoadingId: null,
        detailError: null,
        hasFilters: false,
      },
    })

    expect(wrapper.text()).toContain('队列里没有任务')
    expect(wrapper.text()).toContain('还没有入队记录')
    wrapper.unmount()
  })

  it('展开行按传入的详情渲染，并暴露重试入口', () => {
    const wrapper = mount(IntakeQueueTable, {
      props: {
        state,
        expandedId: 'j1',
        details: { j1: job() },
        detailLoadingId: null,
        detailError: new IntakeApiError('network'),
        hasFilters: false,
      },
    })

    expect(wrapper.text()).toContain('模拟')
    expect(wrapper.text()).toContain('无法连接后端')
    wrapper.unmount()
  })
})

describe('JobRounds：轮次、证据与不适用原因', () => {
  it('展示每测项每轮的证据与模拟标记', () => {
    const wrapper = mount(JobRounds, {
      props: {
        job: job({
          status: 'failed',
          reasons: ['simulation_fixture_unmapped'],
          completed_rounds: 2,
          evidence: [
            {
              round: 1,
              check: 'availability',
              status: 'passed_pending_confirmation',
              reason: null,
              simulated: true,
              executor: 'deterministic_simulation',
              plan_version: 1,
              recorded_at: '2026-12-01T08:00:00Z',
            },
            {
              round: 2,
              check: 'text_authenticity',
              status: 'failed',
              reason: '返回内容缺少必需字段',
              simulated: true,
              executor: 'deterministic_simulation',
              plan_version: 1,
              recorded_at: '2026-12-01T08:01:00Z',
            },
          ],
        }),
      },
    })

    const text = wrapper.text()
    expect(text).toContain('模拟执行器')
    expect(text).toContain('第 1 轮')
    expect(text).toContain('第 2 轮')
    expect(text).toContain('可用性')
    expect(text).toContain('文本真实性')
    expect(text).toContain('返回内容缺少必需字段')
    // 静态行只留测项和符号；模拟标记与执行器收进符号的说明入口。
    expect(text).not.toContain('模拟证据')
    expect(text).not.toContain('deterministic_simulation')
    expect(wrapper.findAll('button[aria-label^="可用性 ·"]')).toHaveLength(1)
    expect(wrapper.findAll('button[aria-label^="文本真实性 ·"]')).toHaveLength(1)
    wrapper.unmount()
  })

  it('每轮只有一个轻量分组：不重复达标文案，也不给每个测项套边框卡', () => {
    const wrapper = mount(JobRounds, {
      props: {
        job: job({
          status: 'passed_pending_confirmation',
          completed_rounds: 1,
          evidence: [
            {
              round: 1,
              check: 'availability',
              status: 'passed_pending_confirmation',
              reason: null,
              simulated: true,
              executor: 'deterministic_simulation',
              plan_version: 1,
              recorded_at: '2026-12-01T08:00:00Z',
            },
            {
              round: 1,
              check: 'text_authenticity',
              status: 'passed_pending_confirmation',
              reason: null,
              simulated: true,
              executor: 'deterministic_simulation',
              plan_version: 1,
              recorded_at: '2026-12-01T08:01:00Z',
            },
          ],
        }),
      },
    })

    const rounds = wrapper.findAll('[data-testid="job-round"]')
    expect(rounds).toHaveLength(1)
    // 轮次分组只留「第 N 轮」，方案版本只在符号说明里出现。
    expect(rounds[0]!.text()).toContain('第 1 轮')
    expect(rounds[0]!.text()).not.toContain('方案 v1')

    // 每个测项只有一行，没有单独一层边框卡。
    const checks = wrapper.findAll('[data-testid="round-check"]')
    expect(checks).toHaveLength(2)
    for (const check of checks) {
      expect(check.classes()).not.toContain('border')
      expect(check.classes()).not.toContain('rounded')
      // 逐项通过只说「通过」，不把任务级「待管理员确认」重复到每个测项。
      expect(check.text()).not.toContain('模拟测试达标')
      expect(check.find('span.sr-only').text()).toBe('通过')
    }

    // 任务级「待确认」与未绑定状态在整块里各出现一次。
    const text = wrapper.text()
    expect(text.match(/未绑定、未同步到任何下游实例/g)).toHaveLength(1)
    expect(text.match(/模拟测试达标 · 待管理员确认/g)).toHaveLength(1)
    wrapper.unmount()
  })

  it('结果符号是说明入口：点按可读状态、模拟标记、执行器、记录时间与方案版本', async () => {
    const wrapper = mount(JobRounds, {
      props: {
        job: job({
          status: 'failed',
          reasons: ['simulation_fixture_unmapped'],
          evidence: [
            {
              round: 2,
              check: 'text_authenticity',
              status: 'failed',
              reason: '返回内容缺少必需字段',
              simulated: true,
              executor: 'deterministic_simulation',
              plan_version: 7,
              recorded_at: '2026-12-01T08:01:00Z',
            },
          ],
        }),
      },
      attachTo: document.body,
    })

    const trigger = wrapper.get('button[aria-label^="文本真实性 · 未通过（模拟证据）"]')
    expect(trigger.attributes('aria-expanded')).toBe('false')
    await trigger.trigger('click')
    await new Promise((resolve) => setTimeout(resolve, 0))

    const panel = document.body.querySelector('[role="dialog"]')!
    expect(panel).not.toBeNull()
    const panelText = panel.textContent ?? ''
    expect(panelText).toContain('未通过')
    expect(panelText).toContain('模拟证据')
    expect(panelText).toContain('deterministic_simulation')
    expect(panelText).toContain('2026')
    expect(panelText).toContain('方案 v7')
    // 失败原因仍在测项旁直接可见，不必打开说明。
    expect(wrapper.get('[data-testid="round-check"]').text()).toContain('返回内容缺少必需字段')
    wrapper.unmount()
  })

  it('六种结果各有不同图形和可访问名称，不只靠颜色', () => {
    const statuses = [
      'passed_pending_confirmation',
      'failed',
      'blocked',
      'not_applicable',
      'queued',
      'running',
    ] as const
    const wrapper = mount(JobRounds, {
      props: {
        job: job({
          status: 'failed',
          evidence: statuses.map((status, index) => ({
            round: 1,
            check: 'availability' as const,
            status,
            reason: status === 'failed' ? '返回内容缺少必需字段' : null,
            simulated: true,
            executor: 'deterministic_simulation',
            plan_version: 1,
            recorded_at: `2026-12-01T08:0${index}:00Z`,
          })),
        }),
      },
    })

    const buttons = wrapper.findAll('button[aria-label^="可用性 ·"]')
    expect(buttons).toHaveLength(statuses.length)
    const labels = buttons.map((button) => button.attributes('aria-label')!)
    expect(new Set(labels).size).toBe(statuses.length)
    expect(labels.every((label) => label.includes('模拟证据'))).toBe(true)

    const shapes = buttons.map((button) => button.get('svg').html())
    expect(new Set(shapes).size).toBe(statuses.length)

    const tones = buttons.map((button) => button.classes().find((cls) => cls.startsWith('text-')))
    expect(tones).toContain('text-success')
    expect(tones).toContain('text-danger')
    expect(tones).toContain('text-warning')
    wrapper.unmount()
  })

  it('不适用任务显示原因，不显示达标口径', () => {
    const wrapper = mount(JobRounds, {
      props: { job: job({ status: 'not_applicable', reasons: ['simulation_image_not_supported'] }) },
    })

    expect(wrapper.text()).toContain('不适用原因')
    expect(wrapper.text()).toContain('绘画测项本期不适用')
    expect(wrapper.text()).toContain('还没有逐轮证据')
    expect(wrapper.text()).not.toContain('模拟测试达标')
    wrapper.unmount()
  })

  it('载入失败时给出错误说明与重试入口', () => {
    const wrapper = mount(JobRounds, {
      props: { error: new IntakeApiError('timeout') },
    })

    expect(wrapper.text()).toContain('后端响应超时')
    expect(wrapper.find('button').text()).toBe('重试')
    wrapper.unmount()
  })
})

describe('小屏布局（390px）', () => {
  it('队列用窄行列表承载，不再依赖带最小宽度的宽表，390px 下不撑破视口', () => {
    // jsdom 不做真实排版：这里断言的是布局契约——队列是不带 min-w 的窄行列表，
    // 内容在行内换行，因此 390px 时不会出现页面级横向溢出。
    const wrapper = mount(IntakeQueueTable, {
      props: {
        state: {
          phase: 'ready',
          items: [job(), job({ id: 'j2', status: 'failed' })],
          total: 2,
          page: 1,
          limit: 25,
          error: null,
        },
        expandedId: null,
        details: {},
        detailLoadingId: null,
        detailError: null,
        hasFilters: false,
      },
    })

    const queueList = wrapper.get('[data-testid="queue-table"]')
    expect(queueList.element.tagName).toBe('UL')
    expect(queueList.classes().some((cls) => cls.startsWith('min-w-'))).toBe(false)
    expect(wrapper.find('table').exists()).toBe(false)
    expect(wrapper.findAll('[data-testid="queue-row"]')).toHaveLength(2)
    wrapper.unmount()
  })
})

describe('IntakeExecutionPanel：执行进度不外推为通过', () => {
  function executionView(overrides: Partial<Execution> = {}, itemsOverrides: Partial<ExecutionView['items']> = {}): ExecutionView {
    return {
      execution: {
        id: 'e1',
        rule_id: 'r1',
        rule_version: 4,
        status: 'running',
        total: 200,
        processed: 25,
        created: 20,
        reused: 3,
        excluded: 2,
        reasons: [],
        attempts: 1,
        created_at: '2026-12-03T00:00:00Z',
        updated_at: '2026-12-03T00:01:00Z',
        ...overrides,
      },
      replayed: false,
      items: {
        phase: 'ready',
        items: [
          { line_id: 'l1', outcome: 'created', job_id: 'j1', created: true, reasons: [], conflicts: [] },
          { line_id: 'l2', outcome: 'reused', job_id: 'j2', created: false, reasons: [], conflicts: [] },
          {
            line_id: 'l3',
            outcome: 'excluded',
            job_id: null,
            created: false,
            reasons: ['multiplier_exceeded'],
            conflicts: [],
          },
        ],
        total: 3,
        page: 1,
        limit: 25,
        error: null,
        ...itemsOverrides,
      },
      polling: true,
      failures: 0,
    }
  }

  it('展示计数、状态与逐线路结论，excluded 不显示任务 ID', () => {
    const wrapper = mount(IntakeExecutionPanel, { props: { view: executionView() } })

    const text = wrapper.text()
    expect(text).toContain('执行处理中')
    expect(text).toContain('25 / 200')
    expect(text).toContain('新建任务')
    expect(text).toContain('沿用任务')
    expect(text).toContain('排除')
    expect(text).toContain('超出倍率上限')
    expect(text).toContain('—')
    expect(text).not.toContain('全部通过')
    wrapper.unmount()
  })

  it('completed 只说范围已遍历，不写成质量通过', () => {
    const wrapper = mount(IntakeExecutionPanel, {
      props: {
        view: executionView(
          { status: 'completed', processed: 200 },
          { items: [], total: 0 },
        ),
      },
    })

    const text = wrapper.text()
    expect(text).toContain('范围已遍历')
    expect(text).toContain('已遍历创建时的目录范围')
    expect(text).toContain('达标也只是待管理员确认')
    expect(text).not.toContain('全部通过')
    wrapper.unmount()
  })

  it('blocked 保留进度并说明需要新键重新执行', () => {
    const wrapper = mount(IntakeExecutionPanel, {
      props: {
        view: executionView({ status: 'blocked', reasons: ['rule_version_changed'] }),
      },
    })

    const text = wrapper.text()
    expect(text).toContain('执行已阻止')
    expect(text).toContain('规则版本已变化')
    expect(text).toContain('新的请求键')
    wrapper.unmount()
  })

  it('轮询暂停时显示恢复入口与失败次数', () => {
    const wrapper = mount(IntakeExecutionPanel, {
      props: { view: { ...executionView(), polling: false, failures: 2 } },
    })

    expect(wrapper.text()).toContain('已暂停刷新')
    expect(wrapper.text()).toContain('第 2 次刷新失败')
    expect(wrapper.findAll('button').map((button) => button.text())).toContain('恢复刷新')
    wrapper.unmount()
  })
})

/** 对话框渲染在 body 的 portal 里，按文字查找按钮。 */
function bodyButton(text: string): HTMLButtonElement | undefined {
  return [...document.querySelectorAll('button')].find(
    (button) => button.textContent?.trim() === text,
  ) as HTMLButtonElement | undefined
}

describe('IntakePage：入队回执丢失', () => {
  it('网络失败不显示「未创建执行」，而是暂未收到回执并可同键查询重放', async () => {
    const api = makeApi({ enqueueRule: vi.fn().mockRejectedValue(new IntakeApiError('network')) })
    const wrapper = mount(IntakePage, {
      props: { api: asApi(api) },
      attachTo: document.body,
    })
    await flushPromises()

    bodyButton('入队')!.click()
    await flushPromises()
    bodyButton('确认入队')!.click()
    await flushPromises()

    const text = document.body.textContent ?? ''
    expect(text).not.toContain('未创建执行')
    expect(text).toContain('暂未收到回执')
    expect(api.enqueueRule).toHaveBeenCalledTimes(1)
    const firstKey = (api.enqueueRule.mock.calls[0] as unknown[])[2]

    bodyButton('查询重放')!.click()
    await flushPromises()

    expect(api.enqueueRule).toHaveBeenCalledTimes(2)
    expect((api.enqueueRule.mock.calls[1] as unknown[])[2]).toBe(firstKey)
    wrapper.unmount()
    document.body.innerHTML = ''
  })
})

describe('IntakePage：受理后跳转与确定拒绝', () => {
  const EXECUTION = {
    id: 'e1',
    rule_id: 'r1',
    rule_version: 4,
    status: 'running' as const,
    total: 10,
    processed: 0,
    created: 0,
    reused: 0,
    excluded: 0,
    reasons: [],
    attempts: 0,
    created_at: '2026-12-03T00:00:00Z',
    updated_at: '2026-12-03T00:00:00Z',
  }

  it('初次受理后切到试测队列，并把焦点放到执行进度标题', async () => {
    const api = makeApi({
      enqueueRule: vi.fn().mockResolvedValue({ execution: EXECUTION, replayed: false }),
      fetchExecutionItems: vi.fn().mockResolvedValue({ items: [], total: 0, page: 1, limit: 25 }),
    })
    const wrapper = mount(IntakePage, {
      props: { api: asApi(api) },
      attachTo: document.body,
    })
    await flushPromises()

    bodyButton('入队')!.click()
    await flushPromises()
    bodyButton('确认入队')!.click()
    await flushPromises()
    // 焦点跳转排在对话框关闭后的宏任务中。
    await new Promise((resolve) => setTimeout(resolve, 0))
    await flushPromises()

    const active = document.querySelector('[data-slot="tabs-trigger"][data-state="active"]')
    expect(active?.textContent).toContain('试测队列')
    expect(document.activeElement?.id).toBe('execution-title')
    wrapper.unmount()
    document.body.innerHTML = ''
  })

  it('受理后自动进入执行进度；重开同一规则显示已受理，发起新的复核换新键再次进入', async () => {
    const second = { ...EXECUTION, id: 'e2' }
    const enqueueRule = vi
      .fn()
      .mockResolvedValueOnce({ execution: EXECUTION, replayed: false })
      .mockResolvedValueOnce({ execution: second, replayed: false })
    const api = makeApi({
      enqueueRule,
      fetchExecutionItems: vi.fn().mockResolvedValue({ items: [], total: 0, page: 1, limit: 25 }),
    })
    const wrapper = mount(IntakePage, {
      props: { api: asApi(api) },
      attachTo: document.body,
    })
    await flushPromises()

    bodyButton('入队')!.click()
    await flushPromises()
    bodyButton('确认入队')!.click()
    await flushPromises()
    await new Promise((resolve) => setTimeout(resolve, 0))
    await flushPromises()
    // 受理后产品自动切到试测队列：对话框关闭，临时的「查看执行进度」不应留在页面上。
    expect(document.querySelector('[data-slot="tabs-trigger"][data-state="active"]')?.textContent).toContain('试测队列')
    expect(document.activeElement?.id).toBe('execution-title')
    expect(bodyButton('查看执行进度')).toBeUndefined()

    // 同一规则版本重开：产品保留已受理回执，真实入口是显式换新键的「发起新的复核」。
    const rulesTab = [...document.querySelectorAll<HTMLElement>('[role="tab"]')]
      .find((el) => el.textContent?.includes('规则与预览'))!
    rulesTab.dispatchEvent(new MouseEvent('mousedown', { bubbles: true, button: 0 }))
    await flushPromises()
    bodyButton('入队')!.click()
    await flushPromises()
    expect(document.body.textContent).toContain('已受理')
    expect(bodyButton('确认入队')).toBeUndefined()
    expect(bodyButton('查看执行进度')).toBeDefined()

    // 负向对照：重开的已受理回执只读，点「查看执行进度」不得再次请求入队。
    expect(enqueueRule).toHaveBeenCalledTimes(1)
    bodyButton('查看执行进度')!.click()
    await flushPromises()
    await new Promise((resolve) => setTimeout(resolve, 0))
    await flushPromises()
    expect(enqueueRule).toHaveBeenCalledTimes(1)
    expect(document.querySelector('[data-slot="tabs-trigger"][data-state="active"]')?.textContent).toContain('试测队列')
    // 再回规则页重开，走显式换新键的「发起新的复核」。
    rulesTab.dispatchEvent(new MouseEvent('mousedown', { bubbles: true, button: 0 }))
    await flushPromises()
    bodyButton('入队')!.click()
    await flushPromises()
    bodyButton('发起新的复核')!.click()
    await flushPromises()
    await new Promise((resolve) => setTimeout(resolve, 0))
    await flushPromises()
    expect(enqueueRule).toHaveBeenCalledTimes(2)
    const [firstKey, secondKey] = enqueueRule.mock.calls.map((call) => call[2])
    expect(secondKey).not.toBe(firstKey)
    expect(document.querySelector('[data-slot="tabs-trigger"][data-state="active"]')?.textContent).toContain('试测队列')
    wrapper.unmount()
    document.body.innerHTML = ''
  })

  it('403 的确定拒绝显示拒绝原因，不显示已受理，也不提供查询重放', async () => {
    const api = makeApi({
      enqueueRule: vi.fn().mockRejectedValue(new IntakeApiError('forbidden', 403)),
    })
    const wrapper = mount(IntakePage, {
      props: { api: asApi(api) },
      attachTo: document.body,
    })
    await flushPromises()

    bodyButton('入队')!.click()
    await flushPromises()
    bodyButton('确认入队')!.click()
    await flushPromises()

    const text = document.body.textContent ?? ''
    expect(text).toContain('没有执行这个操作的权限')
    expect(text).toContain('确定拒绝')
    expect(text).not.toContain('已受理')
    expect(bodyButton('查询重放')).toBeUndefined()
    expect(bodyButton('发起新的复核')).toBeDefined()
    wrapper.unmount()
    document.body.innerHTML = ''
  })

  it('暂未收到回执时关闭再打开仍是同一操作，查询重放沿用原请求键', async () => {
    const api = makeApi({ enqueueRule: vi.fn().mockRejectedValue(new IntakeApiError('network')) })
    const wrapper = mount(IntakePage, {
      props: { api: asApi(api) },
      attachTo: document.body,
    })
    await flushPromises()

    bodyButton('入队')!.click()
    await flushPromises()
    bodyButton('确认入队')!.click()
    await flushPromises()
    const firstKey = (api.enqueueRule.mock.calls[0] as unknown[])[2]

    bodyButton('关闭')!.click()
    await flushPromises()
    expect(document.body.textContent ?? '').not.toContain('暂未收到回执')

    bodyButton('入队')!.click()
    await flushPromises()
    expect(document.body.textContent ?? '').toContain('暂未收到回执')

    bodyButton('查询重放')!.click()
    await flushPromises()

    expect(api.enqueueRule).toHaveBeenCalledTimes(2)
    expect((api.enqueueRule.mock.calls[1] as unknown[])[2]).toBe(firstKey)
    wrapper.unmount()
    document.body.innerHTML = ''
  })
})

describe('IntakeExecutionPanel：停止、恢复与关闭分离', () => {
  function view(polling: boolean): ExecutionView {
    return {
      execution: {
        id: 'e1',
        rule_id: 'r1',
        rule_version: 4,
        status: 'running',
        total: 10,
        processed: 3,
        created: 2,
        reused: 1,
        excluded: 0,
        reasons: [],
        attempts: 1,
        created_at: null,
        updated_at: null,
      },
      replayed: false,
      items: { phase: 'ready', items: [], total: 0, page: 2, limit: 25, error: null },
      polling,
      failures: 0,
    }
  }

  it('停止刷新只发 pause，不触发 close，内容仍可见', async () => {
    const wrapper = mount(IntakeExecutionPanel, { props: { view: view(true) } })

    await wrapper.findAll('button').find((button) => button.text() === '停止刷新')!.trigger('click')

    expect(wrapper.emitted('pause')).toHaveLength(1)
    expect(wrapper.emitted('close')).toBeUndefined()
    expect(wrapper.text()).toContain('3 / 10')
    wrapper.unmount()
  })

  it('暂停后可以恢复，关闭是独立入口', async () => {
    const wrapper = mount(IntakeExecutionPanel, { props: { view: view(false) } })

    await wrapper.findAll('button').find((button) => button.text() === '恢复刷新')!.trigger('click')
    expect(wrapper.emitted('resume')).toHaveLength(1)
    expect(wrapper.emitted('close')).toBeUndefined()

    await wrapper.get('button[aria-label="关闭执行进度"]').trigger('click')
    expect(wrapper.emitted('close')).toHaveLength(1)
    wrapper.unmount()
  })
})

describe('IntakePage：运营首页待办精确直达', () => {
  it('目标任务在当前队列：切到试测队列并原地展开，不开外置详情', async () => {
    const fetchJob = vi.fn().mockResolvedValue(job())
    const api = makeApi({ fetchJobs: vi.fn().mockResolvedValue(page([job()])), fetchJob })
    const wrapper = mount(IntakePage, {
      props: { api: asApi(api), focusJobId: 'j1', focusNonce: 1 },
    })
    await flushPromises()

    const active = wrapper.find('[data-slot="tabs-trigger"][data-state="active"]')
    expect(active.text()).toContain('试测队列')
    expect(wrapper.find('[data-testid="queue-table"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="intake-focus-detail"]').exists()).toBe(false)
    expect(wrapper.find('[aria-label="收起 GPT-5 的逐轮结果"]').exists()).toBe(true)
    expect(fetchJob.mock.calls.some((call) => call[0] === 'j1')).toBe(true)
  })

  it('目标任务不在当前分页：按精确 ID 显示外置详情，不切换筛选、不展开其他行', async () => {
    const fetchJob = vi
      .fn()
      .mockResolvedValue(job({ id: 'j2', candidate: { ...job().candidate, model_name: 'Outside Model' } }))
    const fetchJobs = vi.fn().mockResolvedValue(page([job()]))
    const api = makeApi({ fetchJobs, fetchJob })
    const wrapper = mount(IntakePage, {
      props: { api: asApi(api), focusJobId: 'j2', focusNonce: 1 },
    })
    await flushPromises()

    const panel = wrapper.find('[data-testid="intake-focus-detail"]')
    expect(panel.exists()).toBe(true)
    expect(panel.text()).toContain('按任务 ID 定位')
    expect(panel.text()).toContain('任务 j2')
    expect(panel.text()).toContain('Outside Model')
    // 不在当前队列时不展开任何其他行，也不改筛选重新查询。
    expect(wrapper.find('[aria-label^="收起"]').exists()).toBe(false)
    expect(fetchJobs).toHaveBeenCalledTimes(1)
    const query = fetchJobs.mock.calls[0]![0] as Record<string, unknown>
    // 使用页面原有的默认筛选（只读队列，不改规则/站点/状态），且不因定位再发一次查询。
    expect(query.rule_id).toBeUndefined()
    expect(query.site_id).toBeUndefined()
    expect(query.status).toBe('all')
    expect(fetchJob.mock.calls.some((call) => call[0] === 'j2')).toBe(true)
  })

  it('重复进入换成另一条任务：新 nonce 让外置详情失效，并按新 ID 重新定位', async () => {
    const fetchJob = vi.fn().mockImplementation(async (id: string) => job({ id }))
    const api = makeApi({ fetchJobs: vi.fn().mockResolvedValue(page([job()])), fetchJob })
    const wrapper = mount(IntakePage, {
      props: { api: asApi(api), focusJobId: 'j2', focusNonce: 1 },
    })
    await flushPromises()
    expect(wrapper.find('[data-testid="intake-focus-detail"]').exists()).toBe(true)

    await wrapper.setProps({ focusJobId: 'j1', focusNonce: 2 })
    await flushPromises()
    expect(wrapper.find('[data-testid="intake-focus-detail"]').exists()).toBe(false)
    expect(wrapper.find('[aria-label="收起 GPT-5 的逐轮结果"]').exists()).toBe(true)

    await wrapper.setProps({ focusJobId: null })
    await flushPromises()
    expect(wrapper.find('[data-testid="intake-focus-detail"]').exists()).toBe(false)
  })

  it('详情返回的 ID 与所点任务不一致时按无法核对处理，不显示名称', async () => {
    const fetchJob = vi.fn().mockResolvedValue(job({ id: 'someone-else' }))
    const api = makeApi({ fetchJobs: vi.fn().mockResolvedValue(page([job()])), fetchJob })
    const wrapper = mount(IntakePage, {
      props: { api: asApi(api), focusJobId: 'j2', focusNonce: 1 },
    })
    await flushPromises()

    const panel = wrapper.find('[data-testid="intake-focus-detail"]')
    expect(panel.exists()).toBe(true)
    expect(panel.text()).toContain('任务详情与所选任务不一致')
    expect(panel.text()).not.toContain('GPT-5')
  })
})

describe('IntakePage：紧凑状态概览只标当前读取范围', () => {
  it('规则数是已读取整表；队列数标明当前筛选与本页；状态只统计本页', async () => {
    const api = makeApi({
      fetchRules: vi.fn().mockResolvedValue({ items: [rule(), rule({ id: 'r2', name: 'Claude 入库' })] }),
      fetchJobs: vi.fn().mockResolvedValue({
        items: [
          job({ id: 'j-queued', status: 'queued' }),
          job({ id: 'j-pending', status: 'passed_pending_confirmation' }),
        ],
        total: 9,
        page: 2,
        limit: 2,
      }),
    })
    const wrapper = mount(IntakePage, { props: { api: asApi(api) } })
    await flushPromises()

    const overview = wrapper.get('[data-testid="intake-overview"]')
    expect(overview.get('[data-stat="rules"]').text()).toContain('2')

    const queue = overview.get('[data-stat="queue"]').text()
    expect(queue).toContain('当前筛选队列')
    expect(queue).toContain('9')
    expect(queue).toContain('本页 2 条')
    expect(queue).toContain('第 2 页')

    // 状态计数只来自当前页的两条任务，不用总数推算。
    expect(overview.get('[data-stat="queued"]').text()).toContain('本页排队中')
    expect(overview.get('[data-stat="queued"]').text()).toContain('1')
    expect(overview.get('[data-stat="pending"]').text()).toContain('1')
    expect(overview.get('[data-stat="failed"]').text()).toContain('0')

    // 概览是派生展示：没有额外请求，也不改变已读取范围。
    expect(api.fetchRules).toHaveBeenCalledTimes(1)
    expect(api.fetchJobs).toHaveBeenCalledTimes(1)
    wrapper.unmount()
  })

  it('队列尚未读取时概览不给数字，避免把未知当成 0', async () => {
    const api = makeApi({
      fetchJobs: vi.fn().mockRejectedValue(new IntakeApiError('timeout')),
    })
    const wrapper = mount(IntakePage, { props: { api: asApi(api) } })
    await flushPromises()

    const overview = wrapper.get('[data-testid="intake-overview"]')
    expect(overview.get('[data-stat="queue"]').text()).toContain('—')
    expect(overview.get('[data-stat="queue"]').text()).toContain('尚未读取')
    wrapper.unmount()
  })
})
