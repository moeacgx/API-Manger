import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, h, KeepAlive, nextTick, ref } from 'vue'
import {
  FinanceApiError,
  parseDetail,
  parseHome,
  parseTargetPage,
  type FinanceApi,
  type FinanceDetail,
} from '@/api/finance'
import { reportUnauthorized, rotateSessionEpoch, sessionEpoch } from '@/api/session-guard'
import FinanceOverviewPage from '@/components/finance/FinanceOverviewPage.vue'
import {
  completeDetail,
  homePayload,
  insufficientDetail,
  noRecordsDetail,
  report,
  requestResult,
  targetPage,
  total,
  trafficView,
  type Json,
} from '@/components/finance/finance-fixtures'

// 真实 Vue 组件测试：目标选择、续查、详情口径、权限与 401、KeepAlive 与选择切换。

function targets(selectors: string[], next: string | null = null) {
  return parseTargetPage(targetPage(selectors, next))
}
function detail(payload: Json): FinanceDetail {
  return parseDetail(payload)
}

interface Deferred<T> {
  promise: Promise<T>
  resolve: (value: T) => void
}
function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((res) => {
    resolve = res
  })
  return { promise, resolve }
}

function makeApi(overrides: Partial<Record<keyof FinanceApi, ReturnType<typeof vi.fn>>> = {}) {
  return {
    fetchTargets: vi.fn().mockResolvedValue(targets(['t-a', 't-b'])),
    fetchDetail: vi.fn((target: string) => Promise.resolve(detail(insufficientDetail(target)))),
    fetchHome: vi.fn((selectors: readonly string[]) =>
      Promise.resolve(parseHome(homePayload(selectors.map((target) => insufficientDetail(target))))),
    ),
    ...overrides,
  }
}

async function settle() {
  await flushPromises()
  await flushPromises()
}

function mountPage(api: ReturnType<typeof makeApi>) {
  return mount(FinanceOverviewPage, { props: { api: api as unknown as FinanceApi } })
}

function plain(wrapper: VueWrapper): string {
  return wrapper.text().replace(/\s+/g, ' ')
}

async function pick(wrapper: VueWrapper, index: number) {
  await wrapper.findAll('[data-testid="target-list"] [role="checkbox"]')[index]!.trigger('click')
  await settle()
}

const mounted: VueWrapper[] = []
function track(wrapper: VueWrapper): VueWrapper {
  mounted.push(wrapper)
  return wrapper
}

afterEach(() => {
  while (mounted.length > 0) mounted.pop()!.unmount()
  rotateSessionEpoch()
})

describe('目标选择器：状态要彼此区分', () => {
  it('列出已授权目标，选择之前不请求任何详情', async () => {
    const api = makeApi()
    const wrapper = track(mountPage(api))
    await settle()
    expect(wrapper.findAll('[data-testid="target-list"] li')).toHaveLength(2)
    expect(plain(wrapper)).toContain('model-t-a')
    expect(plain(wrapper)).toContain('Synthetic instance')
    expect(api.fetchDetail).not.toHaveBeenCalled()
    expect(api.fetchHome).not.toHaveBeenCalled()
    expect(wrapper.find('[data-testid="finance-select-prompt"]').exists()).toBe(true)
  })

  it('没有授权目标：明确说明，且不等同于零成本', async () => {
    const wrapper = track(mountPage(makeApi({ fetchTargets: vi.fn().mockResolvedValue(targets([], null)) })))
    await settle()
    const empty = wrapper.find('[data-testid="targets-empty"]')
    expect(empty.exists()).toBe(true)
    expect(empty.text()).toContain('没有已授权的财务目标')
    expect(empty.text()).toContain('不等同于零成本')
    expect(wrapper.find('[data-testid="targets-continue"]').exists()).toBe(false)
  })

  it('空页但带续查游标：显示“仍有续查位置”，继续时原样回传游标，随后出现后续目标', async () => {
    const fetchTargets = vi
      .fn()
      .mockResolvedValueOnce(targets([], 'v2:-:3'))
      .mockResolvedValueOnce(targets(['t-late'], null))
    const wrapper = track(mountPage(makeApi({ fetchTargets })))
    await settle()
    const empty = wrapper.find('[data-testid="targets-empty"]')
    expect(empty.text()).toContain('仍有续查位置')
    expect(empty.text()).not.toContain('没有已授权的财务目标')

    await wrapper.find('[data-testid="targets-continue"]').trigger('click')
    await settle()
    expect(fetchTargets).toHaveBeenCalledTimes(2)
    expect(fetchTargets.mock.calls[1]![0]).toEqual({ limit: 20, cursor: 'v2:-:3' })
    expect(plain(wrapper)).toContain('model-t-late')
    expect(wrapper.find('[data-testid="targets-empty"]').exists()).toBe(false)
  })

  it('短页且有游标：已显示的目标保留，仍可继续查找', async () => {
    const fetchTargets = vi
      .fn()
      .mockResolvedValueOnce(targets(['t-a'], 'v2:74:2'))
      .mockResolvedValueOnce(targets(['t-z'], null))
    const wrapper = track(mountPage(makeApi({ fetchTargets })))
    await settle()
    const more = wrapper.findAll('button').find((button) => button.text().includes('继续查找'))!
    await more.trigger('click')
    await settle()
    expect(wrapper.findAll('[data-testid="target-list"] li')).toHaveLength(2)
    expect(fetchTargets.mock.calls[1]![0]).toEqual({ limit: 20, cursor: 'v2:74:2' })
    expect(wrapper.findAll('button').some((button) => button.text().includes('继续查找'))).toBe(false)
  })

  it('财务读取未开启或暂不可用（503）与瞬时网络错误分开说明，都可重试', async () => {
    const notConfigured = track(
      mountPage(makeApi({ fetchTargets: vi.fn().mockRejectedValue(new FinanceApiError('not_configured', 503)) })),
    )
    await settle()
    expect(plain(notConfigured)).toContain('财务读取未开启或暂不可用')
    expect(notConfigured.findAll('button').some((button) => button.text() === '重试')).toBe(true)

    const fetchTargets = vi
      .fn()
      .mockRejectedValueOnce(new FinanceApiError('network'))
      .mockResolvedValueOnce(targets(['t-a']))
    const transient = track(mountPage(makeApi({ fetchTargets })))
    await settle()
    expect(plain(transient)).toContain('无法连接后端')
    await transient.findAll('button').find((button) => button.text() === '重试')!.trigger('click')
    await settle()
    expect(plain(transient)).toContain('model-t-a')
  })
})

describe('详情口径：已知小计不等于完整总额', () => {
  it('未封窗的真实 HTTP 形状：只显示已知小计 4，完整总额、毛利、倍率都是未知', async () => {
    const wrapper = track(mountPage(makeApi()))
    await settle()
    await pick(wrapper, 0)

    const text = plain(wrapper)
    expect(wrapper.find('[data-testid="finance-partial"]').exists()).toBe(true)
    expect(text).toContain('只显示已知小计')
    expect(text).toContain('资料不足')
    expect(text).toContain('未完整封窗')
    expect(text).toContain('合成数据')
    const totals = plain(wrapper.find('[data-testid="finance-totals"]') as unknown as VueWrapper)
    expect(totals).toContain('4 已知小计')
    expect(totals).toContain('完整总额未知（不是 0）')
    expect(totals).not.toMatch(/完整总额\s*\d/)
    expect(text).toContain('未知（未封窗或证据不完整）')
    expect(text).toContain('倍率不可用（不是付费倍率，也不是 0）')
    expect(text).not.toMatch(/亏损\s*-?\d/)
    // 只读建议要求人工复核。
    const suggestions = wrapper.find('[data-testid="finance-suggestions"]')
    expect(suggestions.text()).toContain('资料不足 / 低覆盖')
    expect(suggestions.text()).toContain('需人工复核')
  })

  it('封窗完整的合成样本：显示完整总额、毛利 -1 和倍率 2，并标明合成、非生产损益', async () => {
    const wrapper = track(
      mountPage(makeApi({ fetchDetail: vi.fn().mockResolvedValue(detail(completeDetail('t-a'))) })),
    )
    await settle()
    await pick(wrapper, 0)
    const text = plain(wrapper)
    expect(wrapper.find('[data-testid="finance-partial"]').exists()).toBe(false)
    expect(text).toContain('证据完整（服务端封窗）')
    expect(text).toContain('完整总额 4')
    expect(text).toContain('合成样本，非生产损益')
    expect(text).toMatch(/毛利-1/)
    expect(wrapper.find('[data-testid="finance-multiplier"]').text()).toContain('2')
    expect(plain(wrapper.find('[data-testid="finance-suggestions"]') as unknown as VueWrapper)).toContain('确认亏损')
  })

  it('请求覆盖不完整、冲突或未知时，即使总额字段非空也不显示完整总额、毛利或倍率', async () => {
    for (const coverage of ['incomplete', 'conflict', 'unknown']) {
      const payload = completeDetail('t-a', {
        report: report({
          revenue: total('3', 1, '3'),
          actual_cost: total('4', 2, '4'),
          estimated_cost: total('2', 1, '2'),
          reconciled_cost: total('4', 2, '4'),
          gross_profit: '-1',
          gross_margin: '-0.33',
          multiplier: { ...(report().multiplier as Json), value: '2', state: 'Complete', coverage: '1' },
          requests: [requestResult({ coverage })],
        }),
      })
      const wrapper = track(mountPage(makeApi({ fetchDetail: vi.fn().mockResolvedValue(detail(payload)) })))
      await settle()
      await pick(wrapper, 0)
      const text = plain(wrapper)
      expect(text).not.toMatch(/完整总额\s*\d/)
      expect(text).not.toMatch(/毛利-1/)
      expect(text).toContain('倍率不可用')
      expect(text).toContain('完整总额未知（不是 0）')
    }
  })

  it('过期资料：显示“资料过期”，没有完整总额', async () => {
    const payload = insufficientDetail('t-a', { state: 'Stale' })
    const wrapper = track(mountPage(makeApi({ fetchDetail: vi.fn().mockResolvedValue(detail(payload)) })))
    await settle()
    await pick(wrapper, 0)
    expect(plain(wrapper)).toContain('资料过期')
    expect(plain(wrapper)).not.toMatch(/完整总额\s*\d/)
  })

  it('没有记录：report 为空，不虚构零成本；时间戳 0 显示为未记录而不是 1970', async () => {
    const wrapper = track(
      mountPage(makeApi({ fetchDetail: vi.fn().mockResolvedValue(detail(noRecordsDetail('t-a'))) })),
    )
    await settle()
    await pick(wrapper, 0)
    const text = plain(wrapper)
    expect(wrapper.find('[data-testid="finance-no-records"]').exists()).toBe(true)
    expect(text).toContain('没有记录')
    expect(text).toContain('不虚构零成本或零收入')
    expect(wrapper.find('[data-testid="finance-totals"]').exists()).toBe(false)
    // 元数据时间戳 0 表示没有记录，显示“未记录”；窗口边界是精确值，不在此列。
    expect(text).toContain('冻结时间 / 水位未记录 / 未记录')
    expect(text).toContain('as_of / 更新时间')
  })

  it('已知的 0 与未知（null）分开显示：0 就是 0，缺失是“未知”', async () => {
    const payload = insufficientDetail('t-a', {
      report: report({
        revenue: total('0', 1, null),
        requests: [
          requestResult({
            revenue: '0',
            actual_cost: null,
            estimated_cost: '2',
            reference_cost: null,
            expected_attempts: null,
            coverage_ratio: null,
          }),
        ],
      }),
    })
    const wrapper = track(mountPage(makeApi({ fetchDetail: vi.fn().mockResolvedValue(detail(payload)) })))
    await settle()
    await pick(wrapper, 0)
    expect(plain(wrapper.find('[data-testid="finance-totals"]') as unknown as VueWrapper)).toContain('0 已知小计')
    await wrapper.find('button[aria-controls^="finance-requests-body-"]').trigger('click')
    const row = plain(wrapper.find('[data-testid="finance-request-row"]') as unknown as VueWrapper)
    expect(row).toContain('0 / 未知 / 2')
    expect(row).toContain('2 / 未知')
  })

  it('十进制字符串原样显示，不四舍五入或转成科学计数法', async () => {
    const payload = insufficientDetail('t-a', {
      report: report({
        revenue: total('1234567890.123456789012345678', 1, null),
        actual_cost: total('0.000000000000000001', 2, null),
      }),
    })
    const wrapper = track(mountPage(makeApi({ fetchDetail: vi.fn().mockResolvedValue(detail(payload)) })))
    await settle()
    await pick(wrapper, 0)
    const text = plain(wrapper)
    expect(text).toContain('1234567890.123456789012345678')
    expect(text).toContain('0.000000000000000001')
    expect(text).not.toMatch(/e[+-]\d/i)
  })

  it('展示失败重试与缓存成本的贡献：只列服务端给出的组件，不补缺失组件', async () => {
    const wrapper = track(mountPage(makeApi()))
    await settle()
    await pick(wrapper, 0)
    await wrapper.find('button[aria-controls^="finance-requests-body-"]').trigger('click')
    const row = plain(wrapper.find('[data-testid="finance-request-row"]') as unknown as VueWrapper)
    expect(row).toContain('尝试 / 预期2 / 2')
    expect(row).toContain('未命中输入 3.00')
    expect(row).toContain('缓存读 1.00')
    expect(row).not.toContain('缓存写')
    expect(row).toContain('2 条')
  })

  it('口径与时效：单位、币种、比较窗口、来源性质、更新时间都在上下文里', async () => {
    const wrapper = track(mountPage(makeApi()))
    await settle()
    await pick(wrapper, 0)
    const text = plain(wrapper)
    expect(text).toContain('百万 Token')
    expect(text).toContain('CNY')
    expect(text).toContain('左闭右开')
    expect(text).toContain('ledger-instance')
    expect(text).toContain('upstream-model')
    expect(text).toContain('服务端读取时间')
    expect(text).toContain('授权 revision')
  })

  it('观察指标只作提示：来源、记录与窗口可回查，不计入账单，也不改变成本口径', async () => {
    const traffic = trafficView()
    const payload = insufficientDetail('t-a', { traffic })
    const wrapper = track(mountPage(makeApi({ fetchDetail: vi.fn().mockResolvedValue(detail(payload)) })))
    await settle()
    await pick(wrapper, 0)
    const view = plain(wrapper.find('[data-testid="finance-traffic"]') as unknown as VueWrapper)
    expect(view).toContain('不计费用 / 账单')
    expect(view).toContain('aggregate_only')
    expect(view).toContain('10 / 8 / 2')
    // 来源引用、记录标识、实例与代数都能和附属段对上。
    expect(view).toContain('traffic-observation:fixture')
    expect(view).toContain('observation-1')
    expect(view).toContain('ledger-instance')
    expect(view).toContain('g1')
    expect(view).toContain('无试测结论')
    expect(view).not.toContain('试测通过')
    expect(plain(wrapper)).not.toMatch(/完整总额\s*\d/)
  })

  it('异目标或伪完整的观察整体不显示，财务金额保持有效', async () => {
    const payload = insufficientDetail('t-a', {
      traffic: trafficView({
        basis: {
          ...(insufficientDetail().basis as Json),
          scope: { ...(insufficientDetail().basis as { scope: Json }).scope, model: 'other-model' },
        },
      }),
    })
    const wrapper = track(mountPage(makeApi({ fetchDetail: vi.fn().mockResolvedValue(detail(payload)) })))
    await settle()
    await pick(wrapper, 0)
    expect(wrapper.find('[data-testid="finance-traffic"]').exists()).toBe(false)
    const text = plain(wrapper)
    expect(text).not.toContain('observation-1')
    expect(text).not.toContain('上游调用')
    // 金额与已知小计不受观察缺失影响。
    expect(plain(wrapper.find('[data-testid="finance-totals"]') as unknown as VueWrapper)).toContain('4 已知小计')

    const pseudo = insufficientDetail('t-a', { traffic: trafficView({}, { complete: true }) })
    const second = track(mountPage(makeApi({ fetchDetail: vi.fn().mockResolvedValue(detail(pseudo)) })))
    await settle()
    await pick(second, 0)
    expect(second.find('[data-testid="finance-traffic"]').exists()).toBe(false)
  })

  it('过期或冲突的观察只按待人工核对的历史显示，不构成当前健康结论', async () => {
    const payload = insufficientDetail('t-a', { traffic: trafficView({ stale: true, conflicting: true }) })
    const wrapper = track(mountPage(makeApi({ fetchDetail: vi.fn().mockResolvedValue(detail(payload)) })))
    await settle()
    await pick(wrapper, 0)
    const section = wrapper.find('[data-testid="finance-traffic"]')
    expect(section.exists()).toBe(true)
    const text = plain(section as unknown as VueWrapper)
    expect(text).toContain('过期')
    expect(text).toContain('冲突')
    expect(wrapper.find('[data-testid="finance-traffic-attention"]').exists()).toBe(true)
    expect(text).toContain('不构成当前线上健康结论')
    expect(text).toContain('无试测结论')
    expect(text).not.toContain('试测通过')
  })

  it('多目标各自独立：不出现跨目标合计、全站毛利或拼接倍率', async () => {
    const api = makeApi()
    const wrapper = track(mountPage(api))
    await settle()
    await pick(wrapper, 0)
    await pick(wrapper, 1)
    expect(api.fetchHome).toHaveBeenCalledTimes(1)
    expect(api.fetchHome.mock.calls[0]![0]).toEqual(['t-a', 't-b'])
    expect(wrapper.findAll('[data-testid="finance-detail"]')).toHaveLength(2)
    const text = plain(wrapper)
    expect(text).toContain('各自独立展示')
    expect(text).not.toMatch(/(合计|总计|全站毛利)\s*-?\d/)
  })

  it('没有目录权威端点：不展示待办数量、最近上新、常用分组、排名或最低折算倍率，也没有路由控制', async () => {
    const wrapper = track(mountPage(makeApi()))
    await settle()
    await pick(wrapper, 0)
    const text = plain(wrapper)
    for (const forbidden of ['最近上新', '常用分组', '待办', '最低折算', '排名', '最低有效倍率']) {
      expect(text).not.toContain(forbidden)
    }
    const buttons = wrapper.findAll('button').map((button) => button.text())
    for (const label of buttons) {
      expect(label).not.toMatch(/暂停|停用|禁用|降权|切换|调度|保存|提交|删除|同步|下线|上线/)
    }
    expect(wrapper.findAll('input[type="text"], textarea, select')).toHaveLength(0)
  })
})

describe('选择器翻页的当前 403：失败即关闭，但保留会话', () => {
  it('第一页已选详情后再翻页遇到 403：清空目标、游标、选择与详情，显示可重新读取', async () => {
    const fetchTargets = vi
      .fn()
      .mockResolvedValueOnce(targets(['t-a', 't-b'], 'v2:62:0'))
      .mockRejectedValueOnce(new FinanceApiError('forbidden', 403))
      .mockResolvedValueOnce(targets(['t-c']))
    const wrapper = track(mountPage(makeApi({ fetchTargets })))
    await settle()
    await pick(wrapper, 0)
    expect(wrapper.find('[data-testid="finance-detail"]').exists()).toBe(true)

    await wrapper.findAll('button').find((button) => button.text().includes('继续查找'))!.trigger('click')
    await settle()

    expect(wrapper.findAll('[data-testid="target-list"] li')).toHaveLength(0)
    expect(wrapper.find('[data-testid="finance-detail"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="finance-select-prompt"]').exists()).toBe(true)
    expect(wrapper.findAll('button').some((button) => button.text().includes('继续查找'))).toBe(false)
    const denied = wrapper.find('[data-testid="targets-forbidden"]')
    expect(denied.exists()).toBe(true)
    expect(denied.text()).toContain('没有财务读取权限')
    expect(denied.text()).toContain('未结束登录会话')

    await wrapper.findAll('button').find((button) => button.text().includes('重新读取列表'))!.trigger('click')
    await settle()
    expect(fetchTargets.mock.calls[2]![0]).toEqual({ limit: 20 })
    expect(wrapper.findAll('[data-testid="target-list"] li')).toHaveLength(1)
    expect(plain(wrapper)).toContain('model-t-c')
    expect(wrapper.find('[data-testid="targets-forbidden"]').exists()).toBe(false)
  })

  it('详情/首页的 403 仍保留目标列表与选择，只清除该次读取的详情', async () => {
    const deny = vi.fn().mockRejectedValue(new FinanceApiError('forbidden', 403))
    const wrapper = track(mountPage(makeApi({ fetchDetail: deny, fetchHome: deny })))
    await settle()
    await pick(wrapper, 0)
    expect(wrapper.find('[data-testid="finance-denied"]').exists()).toBe(true)
    expect(wrapper.findAll('[data-testid="target-list"] li')).toHaveLength(2)
    expect(wrapper.findAll('[data-testid="target-list"] [role="checkbox"]')[0]!.attributes('data-state')).toBe(
      'checked',
    )
    // 目标列表还在，换选另一个目标仍然可读（仍被拒绝，但列表不被清空）。
    await pick(wrapper, 1)
    expect(wrapper.findAll('[data-testid="target-list"] li')).toHaveLength(2)
    expect(wrapper.find('[data-testid="finance-denied"]').exists()).toBe(true)
  })
})

describe('权限与会话：明确拒绝、当前 401、旧 401', () => {
  it('403 明确拒绝：清除已显示的详情，只留下拒绝说明', async () => {
    const fetchDetail = vi
      .fn()
      .mockResolvedValueOnce(detail(insufficientDetail('t-a')))
      .mockRejectedValueOnce(new FinanceApiError('forbidden', 403))
    const wrapper = track(mountPage(makeApi({ fetchDetail })))
    await settle()
    await pick(wrapper, 0)
    expect(wrapper.find('[data-testid="finance-detail"]').exists()).toBe(true)

    await wrapper.findAll('button').find((button) => button.text().includes('重新读取'))!.trigger('click')
    await settle()
    expect(wrapper.find('[data-testid="finance-detail"]').exists()).toBe(false)
    const denied = wrapper.find('[data-testid="finance-denied"]')
    expect(denied.exists()).toBe(true)
    expect(denied.text()).toContain('没有财务读取权限')
    expect(denied.text()).toContain('已清除之前的数据')
    const detailArea = wrapper.find('section[aria-labelledby="finance-details-heading"]')
    expect(detailArea.text()).not.toContain('已知小计')
    expect(detailArea.text()).not.toContain('完整总额')
  })

  it('当前会话的 401：清空目标与详情，显示登录失效（标准流程由会话层返回登录）', async () => {
    const wrapper = track(mountPage(makeApi()))
    await settle()
    await pick(wrapper, 0)
    expect(wrapper.find('[data-testid="finance-detail"]').exists()).toBe(true)

    expect(reportUnauthorized(sessionEpoch())).toBe(true)
    await nextTick()
    expect(wrapper.find('[data-testid="finance-detail"]').exists()).toBe(false)
    expect(wrapper.findAll('[data-testid="target-list"] li')).toHaveLength(0)
    expect(plain(wrapper)).toContain('登录已失效')
  })

  it('旧会话的 401 不会清掉新会话的数据', async () => {
    const wrapper = track(mountPage(makeApi()))
    await settle()
    await pick(wrapper, 0)
    const stale = sessionEpoch()
    rotateSessionEpoch()
    expect(reportUnauthorized(stale)).toBe(false)
    await nextTick()
    expect(wrapper.find('[data-testid="finance-detail"]').exists()).toBe(true)
    expect(wrapper.findAll('[data-testid="target-list"] li')).toHaveLength(2)
    expect(plain(wrapper)).not.toContain('登录已失效')
  })
})

describe('选择与页面切换的栅栏', () => {
  it('先选 A 再选 B：A 的迟到响应不会渲染', async () => {
    const first = deferred<FinanceDetail>()
    const fetchDetail = vi.fn((target: string) =>
      target === 't-a' ? first.promise : Promise.resolve(detail(insufficientDetail(target))),
    )
    const wrapper = track(mountPage(makeApi({ fetchDetail })))
    await settle()
    await pick(wrapper, 0)
    expect(wrapper.find('[data-testid="finance-details-loading"]').exists()).toBe(true)
    // 取消 A、改选 B。
    await wrapper.findAll('[data-testid="target-list"] [role="checkbox"]')[0]!.trigger('click')
    await pick(wrapper, 1)
    first.resolve(detail(insufficientDetail('t-a')))
    await settle()
    const cards = wrapper.findAll('[data-testid="finance-detail"]')
    expect(cards).toHaveLength(1)
    expect(cards[0]!.text()).toContain('t-b')
    expect(cards[0]!.text()).not.toContain('t-a')
  })

  it('KeepAlive 停用：取消在途请求，迟到响应不渲染；再次激活只重读已选目标', async () => {
    const pending = deferred<FinanceDetail>()
    const signals: AbortSignal[] = []
    const fetchDetail = vi.fn((target: string, options?: { signal?: AbortSignal }) => {
      if (options?.signal) signals.push(options.signal)
      return signals.length === 1 ? pending.promise : Promise.resolve(detail(insufficientDetail(target)))
    })
    const api = makeApi({ fetchDetail })
    const show = ref(true)
    const Host = defineComponent({
      setup: () => () =>
        h(KeepAlive, null, {
          default: () => (show.value ? h(FinanceOverviewPage, { api: api as unknown as FinanceApi }) : h('div', 'other')),
        }),
    })
    const wrapper = track(mount(Host))
    await settle()
    await pick(wrapper, 0)
    expect(signals).toHaveLength(1)

    show.value = false
    await settle()
    expect(signals[0]!.aborted).toBe(true)
    pending.resolve(detail(insufficientDetail('t-a')))
    await settle()
    expect(wrapper.find('[data-testid="finance-detail"]').exists()).toBe(false)
    // 停用期间没有任何新请求。
    expect(fetchDetail).toHaveBeenCalledTimes(1)
    expect(api.fetchTargets).toHaveBeenCalledTimes(1)

    show.value = true
    await settle()
    expect(fetchDetail).toHaveBeenCalledTimes(2)
    expect(fetchDetail.mock.calls[1]![0]).toBe('t-a')
    expect(api.fetchHome).not.toHaveBeenCalled()
    expect(wrapper.findAll('[data-testid="finance-detail"]')).toHaveLength(1)
  })

  it('卸载后迟到响应不再写入，也不监听 401', async () => {
    const pending = deferred<FinanceDetail>()
    const api = makeApi({ fetchDetail: vi.fn().mockReturnValue(pending.promise) })
    const wrapper = mountPage(api)
    await settle()
    await pick(wrapper, 0)
    wrapper.unmount()
    pending.resolve(detail(insufficientDetail('t-a')))
    await settle()
    expect(() => reportUnauthorized(sessionEpoch())).not.toThrow()
  })
})

describe('主从布局：目标列表与当前详情分开', () => {
  it('左侧只列已授权目标；右侧只渲染被显式选中的目标', async () => {
    const api = makeApi()
    const wrapper = track(mountPage(api))
    await settle()

    const master = wrapper.get('[data-testid="finance-master"]')
    expect(master.findAll('[data-testid="target-list"] li')).toHaveLength(2)
    expect(master.get('[data-testid="finance-target-count"]').text()).toContain('已读取 2 个授权目标')

    const detail = wrapper.get('[data-testid="finance-detail-region"]')
    expect(detail.find('[data-testid="finance-select-prompt"]').exists()).toBe(true)
    expect(api.fetchDetail).not.toHaveBeenCalled()

    await pick(wrapper, 0)

    expect(detail.find('[data-testid="finance-select-prompt"]').exists()).toBe(false)
    expect(api.fetchDetail).toHaveBeenCalledTimes(1)
    expect(api.fetchDetail.mock.calls[0]![0]).toBe('t-a')
    expect(detail.text()).toContain('t-a')
    expect(detail.text()).not.toContain('t-b')
  })
})
