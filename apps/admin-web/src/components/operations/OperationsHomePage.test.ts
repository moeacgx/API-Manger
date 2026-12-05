import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { IntakeApi, IntakeJob } from '@/api/intake'
import {
  DEMO_HOME_PROVENANCE,
  OperationsApiError,
  type OperationsApi,
  type OperationsHome,
  type ScopeChoice,
} from '@/api/operations'
import { homePayload, intakeJobDetail, job, pending, price, saved } from '@/api/operations-fixtures'
import OperationsHomePage from './OperationsHomePage.vue'

// 组件回归：进入自动读取首个授权范围；首屏依次为待我处理、最近上新、常用分组成本；
// 待办名称来自逐项核对的同源任务详情；点待办按精确 job_id 直达；无范围时暂不可核对；
// 有界扫描不冒充总数；截断/无权限/未知上新如实显示；角色变化使旧待办详情失效；
// 组级报价按卡片展示、演示提醒只按种类进入既有独立页、页内不再挂载财务目标选择器。

function groupQuote(over: Record<string, unknown> = {}) {
  return {
    site_id: 'site-1',
    site_name: '合成站一',
    group_id: 'group-1',
    group_name: '合成组一',
    model_name: 'fixture-model',
    minimum_comparable: price(),
    ...over,
  }
}

const A: ScopeChoice = { category_key: 'codex', model_key: 'model-a' }
const B: ScopeChoice = { category_key: 'claude', model_key: 'model-b' }

function makeApi(over: Partial<OperationsApi> = {}): OperationsApi {
  return {
    fetchChoices: vi.fn(async () => ({ choices: [A, B], page: 1, hasMore: false })),
    fetchHome: vi.fn(async () => homePayload() as unknown as OperationsHome),
    ...over,
  }
}

function makeIntakeApi(over: Partial<Pick<IntakeApi, 'fetchJob'>> = {}): Pick<IntakeApi, 'fetchJob'> {
  return { fetchJob: vi.fn(async () => intakeJobDetail() as unknown as IntakeJob), ...over }
}

let wrappers: VueWrapper[] = []

async function open(
  api: OperationsApi,
  intakeApi: Pick<IntakeApi, 'fetchJob'> = makeIntakeApi(),
  role = 'administrator',
) {
  const wrapper = mount(OperationsHomePage, { props: { role, api, intakeApi }, attachTo: document.body })
  wrappers.push(wrapper)
  await flushPromises()
  return wrapper
}

async function revealScope(wrapper: VueWrapper) {
  const summary = wrapper.find('[data-testid="ops-scope-summary"]')
  if (summary.exists() && summary.attributes('aria-expanded') === 'false') {
    await summary.trigger('click')
    await flushPromises()
  }
}

async function pick(wrapper: VueWrapper, model: string) {
  await revealScope(wrapper)
  await wrapper.find('button[data-model="' + model + '"]').trigger('click')
  await flushPromises()
}

function text(wrapper: VueWrapper): string {
  return wrapper.text().replace(/\s+/g, ' ')
}

function precedes(a: Element, b: Element): boolean {
  return Boolean(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING)
}

afterEach(() => {
  for (const wrapper of wrappers) wrapper.unmount()
  wrappers = []
  document.body.innerHTML = ''
})

describe('运营首页页面', () => {
  it('进入自动读取首个授权范围，首屏依次为待办、最近上新、常用分组成本', async () => {
    const api = makeApi()
    const wrapper = await open(api)
    expect(api.fetchChoices).toHaveBeenCalledTimes(1)
    expect(api.fetchHome).toHaveBeenCalledTimes(1)
    expect(vi.mocked(api.fetchHome).mock.calls[0]![0]).toEqual(A)
    const todo = wrapper.find('[data-testid="ops-pending"]').element
    const recent = wrapper.find('[data-testid="ops-recent"]').element
    const cost = wrapper.find('[data-testid="ops-cost-section"]').element
    expect(precedes(todo, recent)).toBe(true)
    expect(precedes(recent, cost)).toBe(true)
  })

  it('已选精确范围时范围列表默认收起，摘要给出当前范围与更换入口', async () => {
    const api = makeApi()
    const wrapper = await open(api)
    // 默认范围照旧自动读取，但 7 个模型不再常驻首屏。
    expect(api.fetchHome).toHaveBeenCalledTimes(1)
    expect(wrapper.find('ul[aria-label="可选范围"]').exists()).toBe(false)
    const summary = wrapper.find('[data-testid="ops-scope-summary"]')
    expect(summary.exists()).toBe(true)
    expect(summary.text()).toContain('model-a')
    expect(summary.text()).toContain('codex')
    expect(summary.text()).toContain('更换范围')
    expect(summary.attributes('aria-expanded')).toBe('false')
    // 摘要属于成本区，不会挤到待办、最近上新之前。
    const cost = wrapper.find('[data-testid="ops-cost-section"]').element
    expect(cost.contains(summary.element)).toBe(true)
  })

  it('显式展开后才能更换范围，仍按精确用途与模型键读取并在选择后收起', async () => {
    const api = makeApi()
    const wrapper = await open(api)
    await revealScope(wrapper)
    expect(wrapper.find('ul[aria-label="可选范围"]').exists()).toBe(true)

    await wrapper.find('button[data-model="model-b"]').trigger('click')
    await flushPromises()
    expect(api.fetchHome).toHaveBeenCalledTimes(2)
    expect(vi.mocked(api.fetchHome).mock.calls[1]![0]).toEqual(B)
    expect(wrapper.find('ul[aria-label="可选范围"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="ops-scope-summary"]').text()).toContain('model-b')
    expect(wrapper.find('[data-testid="ops-scope-summary"]').attributes('aria-expanded')).toBe('false')
  })

  it('没有可选范围时选择器空状态直接可见，不套用收起摘要', async () => {
    const api = makeApi({ fetchChoices: vi.fn(async () => ({ choices: [], page: 1, hasMore: false })) })
    const wrapper = await open(api)
    expect(wrapper.find('[data-testid="ops-scope-summary"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="ops-scope-empty"]').exists()).toBe(true)
  })

  it('范围读取被拒绝时错误与重试直接可见，不套用收起摘要', async () => {
    const api = makeApi({
      fetchChoices: vi.fn(async () => {
        throw new OperationsApiError('forbidden', 403)
      }),
    })
    const wrapper = await open(api)
    expect(wrapper.find('[data-testid="ops-scope-summary"]').exists()).toBe(false)
    const box = wrapper.find('[data-testid="ops-scope-error"]')
    expect(box.exists()).toBe(true)
    expect(box.text()).toContain('没有读取权限')
    expect(box.findAll('button').some((button) => button.text().includes('重新读取范围'))).toBe(true)
  })

  it('待办口径默认隐藏在帮助入口，点开才显示；计数、扫描说明与行内状态仍在首屏', async () => {
    const wrapper = await open(makeApi())
    // 默认不显示解释段落；计数是当前可见条目，覆盖与省略只放进帮助。
    expect(wrapper.text()).not.toContain('不代表同意接入')
    expect(wrapper.find('[data-testid="ops-pending-summary"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="ops-pending-count"]').text()).toBe('1')
    expect(wrapper.find('button[data-job-id="ready-job"]').text()).toContain('为什么')
    // 有详情时主行用对象名，不露出规则/实例/线路内部键。
    const row = wrapper.find('button[data-job-id="ready-job"]').text()
    expect(row).toContain('Fixture Model')
    expect(row).not.toContain('home-rule')
    expect(row).not.toContain('line-1')

    const help = wrapper.get('button[aria-label="待办口径：说明"]')
    expect(help.attributes('aria-expanded')).toBe('false')
    await help.trigger('click')
    await new Promise((resolve) => setTimeout(resolve, 0))
    const panel = document.body.querySelector('[role="dialog"]')!
    expect(panel.textContent).toContain('不代表同意接入')
    expect(panel.textContent).toContain('不是待办总数')
    expect(panel.textContent).toContain('省略数量不代表待办减少')
    expect(panel.textContent).toContain('3 条省略')
  })

  it('待办显示模型、站点、分组与“模拟通过、待人工确认”状态', async () => {
    const intakeApi = makeIntakeApi()
    const wrapper = await open(makeApi(), intakeApi)
    expect(intakeApi.fetchJob).toHaveBeenCalledWith('ready-job', expect.anything())
    const item = wrapper.find('button[data-job-id="ready-job"]')
    expect(item.exists()).toBe(true)
    const body = item.text()
    expect(body).toContain('Fixture Model')
    expect(body).toContain('Fixture Site')
    expect(body).toContain('Fixture Group')
    expect(item.find('[data-testid="ops-todo-status"]').text()).toContain('试测通过待审')
  })

  it('点待办按精确 job_id 发出直达事件，不触发通用导航', async () => {
    const wrapper = await open(makeApi())
    await wrapper.find('button[data-job-id="ready-job"]').trigger('click')
    expect(wrapper.emitted('openJob')).toEqual([['ready-job']])
    expect(wrapper.emitted('navigate')).toBeUndefined()
  })

  it('没有可用范围时待办显示暂不可核对，而不是没有待办', async () => {
    const api = makeApi({ fetchChoices: vi.fn(async () => ({ choices: [], page: 1, hasMore: false })) })
    const wrapper = await open(api)
    expect(api.fetchHome).not.toHaveBeenCalled()
    const box = wrapper.find('[data-testid="ops-todo-unverifiable"]')
    expect(box.exists()).toBe(true)
    expect(box.text()).toContain('暂不可核对')
    expect(box.text()).toContain('没有待办')
  })

  it('范围读取失败时待办也暂不可核对', async () => {
    const api = makeApi({
      fetchChoices: vi.fn(async () => {
        throw new OperationsApiError('unavailable', 503)
      }),
    })
    const wrapper = await open(api)
    const box = wrapper.find('[data-testid="ops-todo-unverifiable"]')
    expect(box.exists()).toBe(true)
    expect(box.text()).toContain('读取失败')
  })

  it('角色变化后旧待办详情失效，不残留旧名称', async () => {
    const pendingSecond: { resolve: ((value: IntakeJob) => void) | null } = { resolve: null }
    const fetchJob = vi
      .fn()
      .mockResolvedValueOnce(intakeJobDetail() as unknown as IntakeJob)
      .mockImplementationOnce(() => new Promise<IntakeJob>((resolve) => (pendingSecond.resolve = resolve)))
    const wrapper = await open(makeApi(), { fetchJob } as Pick<IntakeApi, 'fetchJob'>)
    expect(wrapper.find('button[data-job-id="ready-job"]').text()).toContain('Fixture Model')

    await wrapper.setProps({ role: 'reader' })
    await flushPromises()
    expect(wrapper.find('button[data-job-id="ready-job"]').text()).not.toContain('Fixture Model')

    // 收尾：放掉挂起的请求，避免遗留未决 Promise。
    pendingSecond.resolve?.(intakeJobDetail() as unknown as IntakeJob)
    await flushPromises()
  })

  it('显式选择有界扫描结果按口径展示，截断时不声称总数', async () => {
    const capped = pending({ truncated: true, scanned: 50, omitted: 0, items: [job()] })
    const fetchHome = vi.fn(async () => homePayload({ pending_approvals: capped }) as unknown as OperationsHome)
    const wrapper = await open(makeApi({ fetchHome }))
    // 截断状态仍在首屏可见。
    expect(wrapper.find('[data-state="truncated"]').text()).toContain('仍可能有没有检查到的待审批任务')
    expect(text(wrapper)).toContain('不是待办总数')
    // 扫描数量是可打开帮助里的口径，不占首屏。
    const help = wrapper.get('button[aria-label="待办口径：说明"]')
    await help.trigger('click')
    await new Promise((resolve) => setTimeout(resolve, 0))
    expect(document.body.querySelector('[role="dialog"]')!.textContent).toMatch(/检查了 50 条候选/)
  })

  it('审批无权限不是“没有待办”', async () => {
    const denied = pending({ state: 'forbidden', items: [], scanned: 0, omitted: 0, reason: null })
    const fetchHome = vi.fn(async () => homePayload({ pending_approvals: denied }) as unknown as OperationsHome)
    const wrapper = await open(makeApi({ fetchHome }))
    expect(wrapper.find('[data-state="forbidden"]').text()).toContain('没有审批绑定权限')
    expect(wrapper.find('[data-state="no-items"]').exists()).toBe(false)
  })

  it('最近上新如实显示不可用，不伪造列表或数量', async () => {
    const wrapper = await open(makeApi())
    const recent = wrapper.find('[data-testid="ops-recent"]')
    expect(recent.find('[data-state="unavailable"]').exists()).toBe(true)
    expect(recent.text()).toContain('暂不可用')
    expect(recent.text()).toContain('历史覆盖未知')
    expect(recent.findAll('li')).toHaveLength(0)
  })

  it('价格范围被截断时不给最低倍率，没有可比报价时不写成 0', async () => {
    const cappedSaved = saved({
      scanned: 200, comparable: 150, excluded: 50, truncated: true, scope_complete: false,
      minimum_comparable: null, group_quotes: { items: [], truncated: false },
    })
    const fetchHome = vi.fn(async () => homePayload({ saved_site_groups: cappedSaved }) as unknown as OperationsHome)
    const wrapper = await open(makeApi({ fetchHome }))
    expect(wrapper.find('[data-state="minimum"]').exists()).toBe(false)
    expect(wrapper.find('[data-state="truncated"]').exists()).toBe(true)
    expect(wrapper.find('[data-state="no-groups"]').exists()).toBe(false)
    expect(text(wrapper)).toContain('不给出最低倍率')
    const none = saved({ scanned: 3, comparable: 0, excluded: 3, minimum_comparable: null })
    fetchHome.mockResolvedValueOnce(homePayload({ saved_site_groups: none }) as unknown as OperationsHome)
    await wrapper.findAll('button').find((b) => b.text().includes('重新读取') && !b.text().includes('范围'))!.trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-state="none"]').text()).toContain('不等于价格为 0')
  })

  it('内部链接只发出导航事件：入库与财务核对', async () => {
    const wrapper = await open(makeApi())
    await wrapper.find('[data-testid="ops-open-intake"]').trigger('click')
    await wrapper.find('[data-testid="ops-open-finance"]').trigger('click')
    expect(wrapper.emitted('navigate')).toEqual([['intake'], ['finance']])
  })

  it('首页 403 清除数据并保留范围列表；503 提供重试', async () => {
    const fetchHome = vi
      .fn()
      .mockRejectedValueOnce(new OperationsApiError('forbidden', 403))
      .mockRejectedValueOnce(new OperationsApiError('unavailable', 503))
    const wrapper = await open(makeApi({ fetchHome }))
    expect(wrapper.find('[data-testid="ops-denied"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="ops-pending"]').exists()).toBe(true)
    await pick(wrapper, 'model-b')
    expect(wrapper.find('[data-testid="ops-error"]').text()).toContain('服务暂时不可用')
    await revealScope(wrapper)
    expect(wrapper.findAll('ul[aria-label="可选范围"] button')).toHaveLength(2)
  })

  it('键盘与窄屏：范围项是原生按钮、触达高度足够，布局不固定宽度', async () => {
    const wrapper = await open(makeApi())
    await revealScope(wrapper)
    const button = wrapper.find('button[data-model="model-a"]')
    expect(button.element.tagName).toBe('BUTTON')
    expect(button.attributes('type')).toBe('button')
    expect(button.classes()).toContain('min-h-11')
    expect(button.classes()).toContain('w-full')
    expect(wrapper.find('[data-testid="operations-home"]').classes().join(' ')).not.toContain('w-[19rem]')
  })

  it('页内不再挂载财务目标选择器，只保留财务入口', async () => {
    const wrapper = await open(makeApi())
    expect(wrapper.find('[data-testid="ops-finance"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="ops-finance-open"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="ops-open-finance"]').exists()).toBe(true)
  })

  it('group_quotes 卡片：按组给最低可比倍率，实际倍率保持待核对，缺报价不补 0', async () => {
    const quotes = {
      items: [
        groupQuote({ group_id: 'group-a', group_name: '组 A', minimum_comparable: null }),
        groupQuote({
          site_id: 'site-1',
          group_id: 'group-b',
          group_name: '组 B',
          minimum_comparable: price({
            group_id: 'group-b',
            effective_multiplier: '0.31',
            checked_at: '2026-12-03T11:58:00.000000Z',
          }),
        }),
      ],
      truncated: false,
    }
    const fetchHome = vi.fn(async () =>
      homePayload({ saved_site_groups: saved({ group_quotes: quotes }) }) as unknown as OperationsHome,
    )
    const wrapper = await open(makeApi({ fetchHome }))

    const grid = wrapper.get('[data-testid="ops-cost-cards"]')
    expect(grid.classes().join(' ')).toContain('lg:grid-cols-3')
    const cards = grid.findAll('article')
    expect(cards).toHaveLength(2)
    // 有报价的组：两种倍率与“待核对”可见；每张卡不再重复来源说明。
    expect(cards[1]!.text()).toContain('最低可比倍率')
    expect(cards[1]!.text()).toContain('实际综合倍率')
    expect(cards[1]!.text()).toContain('0.31×')
    expect(cards[1]!.text()).toContain('待核对')
    expect(cards[1]!.text()).not.toContain('目录报价')
    expect(cards[1]!.text()).not.toMatch(/实际综合倍率\s*0(?:\.0+)?×/)
    // 没有可用报价的组：不显示金额，也不借用邻组价格。
    expect(cards[0]!.text()).toContain('暂无可比报价')
    expect(cards[0]!.text()).not.toContain('0.31×')
  })

  it('演示投影：提醒按种类进入既有独立页，成本卡标注演示数据，待审仍按 job 直达', async () => {
    const demoHome = {
      provenance: DEMO_HOME_PROVENANCE,
      alerts: [
        { id: 'a1', kind: 'cost_unreconciled', title: '成本未对账', reason: '账本缺 2 天' },
        { id: 'a2', kind: 'capacity', title: '容量告警', reason: '429 升高' },
        { id: 'a3', kind: 'suspected_loss', title: '疑似亏损', reason: '实付高于收入' },
      ],
      costs: [
        {
          site_id: 'site-1',
          site_name: '合成站一',
          group_id: 'group-1',
          group_name: '合成组一',
          model_name: 'fixture-model',
          quote_multiplier: '0.24',
          actual_multiplier: '0.31',
          actual_reason: null,
          coverage: '对账覆盖 5/7 日',
        },
        {
          site_id: 'site-2',
          site_name: '合成站二',
          group_id: 'group-2',
          group_name: '合成组二',
          model_name: 'fixture-model',
          quote_multiplier: null,
          actual_multiplier: null,
          actual_reason: '资料不足',
          coverage: null,
        },
      ],
    }
    const fetchHome = vi.fn(async () => homePayload({ demo_home: demoHome }) as unknown as OperationsHome)
    const wrapper = await open(makeApi({ fetchHome }))

    // 计数 = 可复核待办 1 + 提醒 3，并在标题旁只留一个演示提示。
    expect(wrapper.find('[data-testid="ops-pending-count"]').text()).toBe('4')
    expect(wrapper.find('[data-testid="ops-demo-hint"]').text()).toContain('演示数据')
    // 两组之间没有常驻说明行。
    expect(wrapper.text()).not.toContain('本机合成提醒')

    // 真实待审与演示提醒在同一个连续清单里（四条同卡）。
    const list = wrapper.get('[data-testid="ops-todo-list"]')
    const rows = list.findAll('li > button')
    expect(rows).toHaveLength(4)
    expect(rows[0]!.attributes('data-job-id')).toBe('ready-job')
    expect(rows.slice(1).map((row) => row.attributes('data-alert-kind'))).toEqual([
      'cost_unreconciled',
      'capacity',
      'suspected_loss',
    ])

    // 成本未对账与疑似亏损 → 财务核对；容量告警 → 流量历史。
    await rows[1]!.trigger('click')
    await rows[2]!.trigger('click')
    await rows[3]!.trigger('click')
    expect(wrapper.emitted('navigate')).toEqual([['finance'], ['traffic'], ['finance']])
    // 提醒不是待审：不会按 job 直达。
    expect(wrapper.emitted('openJob')).toBeUndefined()

    // 待审仍按精确 job 直达。
    await wrapper.find('button[data-job-id="ready-job"]').trigger('click')
    expect(wrapper.emitted('openJob')).toEqual([['ready-job']])

    // 演示成本卡：明确标注演示数据，无证据的数额不显示。
    const grid = wrapper.get('[data-testid="ops-cost-cards"]')
    expect(wrapper.find('[data-testid="ops-price-demo"]').text()).toContain('演示数据')
    const cards = grid.findAll('article')
    expect(cards).toHaveLength(2)
    expect(cards[0]!.text()).toContain('0.24×')
    expect(cards[0]!.text()).toContain('0.31×')
    expect(cards[1]!.text()).toContain('待核对')
    expect(cards[1]!.text()).not.toContain('资料不足')
    expect(cards[1]!.find('button[aria-label$="实际综合倍率：说明"]').exists()).toBe(true)
    expect(cards[1]!.text()).not.toMatch(/\d+\.\d+×/)
  })
})
