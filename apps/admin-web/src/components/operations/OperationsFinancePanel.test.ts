import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, h, KeepAlive, nextTick, ref } from 'vue'
import { FinanceApiError, parseDetail, parseHome, parseTargetPage, type FinanceApi, type FinanceDetail } from '@/api/finance'
import type { OperationsApi, OperationsHome, ScopeChoice } from '@/api/operations'
import { homePayload as opsHomePayload } from '@/api/operations-fixtures'
import { reportUnauthorized, rotateSessionEpoch, sessionEpoch } from '@/api/session-guard'
import { completeDetail, homePayload, insufficientDetail, targetPage, type Json } from '@/components/finance/finance-fixtures'
import OperationsHomePage from './OperationsHomePage.vue'

// 运营首页内的财务区块：默认收起、主动打开才读取；只用登记选择器；
// 已对账有值、资料不足不补零；财务异常不影响目录三块；关闭/换角色/停用/401 后旧请求不落地。

const SCOPE: ScopeChoice = { category_key: 'codex', model_key: 'model-a' }

function detail(payload: Json): FinanceDetail {
  return parseDetail(payload)
}
function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((res) => {
    resolve = res
  })
  return { promise, resolve }
}
function makeOps(): OperationsApi {
  return {
    fetchChoices: vi.fn(async () => ({ choices: [SCOPE], page: 1, hasMore: false })),
    fetchHome: vi.fn(async () => opsHomePayload() as unknown as OperationsHome),
  }
}
function makeFin(over: Record<string, ReturnType<typeof vi.fn>> = {}) {
  return {
    fetchTargets: vi.fn().mockResolvedValue(parseTargetPage(targetPage(['t-a', 't-b']))),
    fetchDetail: vi.fn((target: string) => Promise.resolve(detail(insufficientDetail(target)))),
    fetchHome: vi.fn((selectors: readonly string[]) =>
      Promise.resolve(parseHome(homePayload(selectors.map((target) => insufficientDetail(target))))),
    ),
    ...over,
  }
}
type Fin = ReturnType<typeof makeFin>

const mounted: VueWrapper[] = []
async function settle() {
  await flushPromises()
  await flushPromises()
}
async function open(fin: Fin, ops: OperationsApi = makeOps(), role = 'administrator') {
  const wrapper = mount(OperationsHomePage, {
    props: { role, api: ops, financeApi: fin as unknown as FinanceApi },
    attachTo: document.body,
  })
  mounted.push(wrapper)
  await settle()
  return wrapper
}
async function openFinance(wrapper: VueWrapper) {
  await wrapper.find('[data-testid="ops-finance-open"]').trigger('click')
  await settle()
}
async function pickTarget(wrapper: VueWrapper, index: number) {
  await wrapper.findAll('[data-testid="target-list"] [role="checkbox"]')[index]!.trigger('click')
  await settle()
}
/** 首页默认已选中首个范围，范围列表收起为摘要；先展开摘要再点具体范围。 */
async function pickScope(wrapper: VueWrapper, model = 'model-a') {
  const summary = wrapper.find('[data-testid="ops-scope-summary"]')
  if (summary.exists() && summary.attributes('aria-expanded') === 'false') {
    await summary.trigger('click')
    await settle()
  }
  await wrapper.find(`button[data-model="${model}"]`).trigger('click')
  await settle()
}
function finText(wrapper: VueWrapper): string {
  return wrapper.find('[data-testid="ops-finance"]').text().replace(/\s+/g, ' ')
}

afterEach(() => {
  while (mounted.length > 0) mounted.pop()!.unmount()
  document.body.innerHTML = ''
  rotateSessionEpoch()
})

describe('运营首页财务区块：主动打开与精确选择', () => {
  it('默认收起：进入首页、选择目录范围都不读取任何财务接口', async () => {
    const fin = makeFin()
    const wrapper = await open(fin)
    await pickScope(wrapper)
    expect(wrapper.find('[data-testid="ops-finance-idle"]').exists()).toBe(true)
    expect(fin.fetchTargets).not.toHaveBeenCalled()
    expect(fin.fetchDetail).not.toHaveBeenCalled()
    expect(fin.fetchHome).not.toHaveBeenCalled()
  })

  it('打开后只读登记目标列表，不自动选择、不预取详情；选中后用精确选择器而非目录键读取', async () => {
    const fin = makeFin()
    const ops = makeOps()
    const wrapper = await open(fin, ops)
    await openFinance(wrapper)
    expect(fin.fetchTargets).toHaveBeenCalledTimes(1)
    expect(wrapper.findAll('[data-testid="target-list"] li')).toHaveLength(2)
    expect(fin.fetchDetail).not.toHaveBeenCalled()
    expect(wrapper.find('[data-testid="ops-finance-prompt"]').exists()).toBe(true)
    await pickTarget(wrapper, 1)
    expect(fin.fetchDetail).toHaveBeenCalledTimes(1)
    expect(fin.fetchDetail.mock.calls[0]![0]).toBe('t-b')
    // 进入首页时只读取默认范围一次；选中财务目标不会触发运营首页读取。
    expect(ops.fetchHome).toHaveBeenCalledTimes(1)
  })

  it('已对账有值：完整总额、毛利、倍率照服务端显示，标明合成；来源引用可展开核对', async () => {
    const fin = makeFin({ fetchDetail: vi.fn().mockResolvedValue(detail(completeDetail('t-a'))) })
    const wrapper = await open(fin)
    await openFinance(wrapper)
    await pickTarget(wrapper, 0)
    const text = finText(wrapper)
    expect(text).toContain('完整总额 4')
    expect(text).toMatch(/毛利-1/)
    expect(text).toContain('合成样本，非生产损益')
    expect(wrapper.find('[data-testid="finance-multiplier"]').text()).toContain('2')
    expect(text).toContain('CNY')
    expect(text).toContain('百万 Token')
    await wrapper.find('button[aria-controls^="finance-evidence-body-"]').trigger('click')
    expect(finText(wrapper)).toContain('finance-fixture · ledger-instance · g1 · request-1')
  })

  it('资料不足不补零；目录最低倍率不冒充实际倍率', async () => {
    const wrapper = await open(makeFin())
    await pickScope(wrapper)
    expect(wrapper.find('[data-state="minimum"]').text()).toContain('0.2×')
    await openFinance(wrapper)
    await pickTarget(wrapper, 0)
    const text = finText(wrapper)
    expect(text).toContain('只显示已知小计')
    expect(text).toContain('完整总额未知（不是 0）')
    expect(text).toContain('倍率不可用（不是付费倍率，也不是 0）')
    expect(text).not.toMatch(/完整总额\s*\d/)
    expect(text).not.toContain('0.2×')
  })

  it('财务详情 403 只清除财务区块，目录三块仍保留', async () => {
    const fin = makeFin({ fetchDetail: vi.fn().mockRejectedValue(new FinanceApiError('forbidden', 403)) })
    const wrapper = await open(fin)
    await pickScope(wrapper)
    await openFinance(wrapper)
    await pickTarget(wrapper, 0)
    expect(wrapper.find('[data-testid="ops-finance-denied"]').text()).toContain('没有财务读取权限')
    expect(wrapper.find('[data-testid="ops-pending"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="ops-price"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="ops-recent"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="ops-denied"]').exists()).toBe(false)
  })
})

describe('运营首页财务区块：旧请求不得覆盖新范围', () => {
  it('先选 A 再改选 B：A 的迟到响应不渲染', async () => {
    const first = deferred<FinanceDetail>()
    const fetchDetail = vi.fn((target: string) =>
      target === 't-a' ? first.promise : Promise.resolve(detail(insufficientDetail(target))),
    )
    const wrapper = await open(makeFin({ fetchDetail }))
    await openFinance(wrapper)
    await pickTarget(wrapper, 0)
    await pickTarget(wrapper, 0)
    await pickTarget(wrapper, 1)
    first.resolve(detail(insufficientDetail('t-a')))
    await settle()
    const cards = wrapper.findAll('[data-testid="finance-detail"]')
    expect(cards).toHaveLength(1)
    expect(cards[0]!.text()).toContain('t-b')
    expect(cards[0]!.text()).not.toContain('t-a')
  })

  it('关闭区块取消在途读取，迟到响应不渲染；再次打开必须重新显式读取', async () => {
    const pending = deferred<FinanceDetail>()
    const signals: AbortSignal[] = []
    const fetchDetail = vi.fn((_target: string, options?: { signal?: AbortSignal }) => {
      if (options?.signal) signals.push(options.signal)
      return pending.promise
    })
    const fin = makeFin({ fetchDetail })
    const wrapper = await open(fin)
    await openFinance(wrapper)
    await pickTarget(wrapper, 0)
    await wrapper.find('[data-testid="ops-finance-close"]').trigger('click')
    await settle()
    expect(signals[0]!.aborted).toBe(true)
    pending.resolve(detail(insufficientDetail('t-a')))
    await settle()
    expect(wrapper.find('[data-testid="finance-detail"]').exists()).toBe(false)
    expect(fin.fetchTargets).toHaveBeenCalledTimes(1)
    await openFinance(wrapper)
    expect(fin.fetchTargets).toHaveBeenCalledTimes(2)
    expect(wrapper.find('[data-testid="ops-finance-prompt"]').exists()).toBe(true)
    expect(fin.fetchDetail).toHaveBeenCalledTimes(1)
  })

  it('角色变化：财务区块回到收起状态，在途读取被取消', async () => {
    const pending = deferred<FinanceDetail>()
    const signals: AbortSignal[] = []
    const fetchDetail = vi.fn((_target: string, options?: { signal?: AbortSignal }) => {
      if (options?.signal) signals.push(options.signal)
      return pending.promise
    })
    const fin = makeFin({ fetchDetail })
    const wrapper = await open(fin)
    await openFinance(wrapper)
    await pickTarget(wrapper, 0)
    await wrapper.setProps({ role: 'reader' })
    await settle()
    expect(signals[0]!.aborted).toBe(true)
    pending.resolve(detail(insufficientDetail('t-a')))
    await settle()
    expect(wrapper.find('[data-testid="ops-finance-body"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="ops-finance-idle"]').exists()).toBe(true)
    expect(fin.fetchTargets).toHaveBeenCalledTimes(1)
  })

  it('KeepAlive 停用取消在途读取；重新激活只重读已选目标', async () => {
    const pending = deferred<FinanceDetail>()
    const signals: AbortSignal[] = []
    const fetchDetail = vi.fn((target: string, options?: { signal?: AbortSignal }) => {
      if (options?.signal) signals.push(options.signal)
      return signals.length === 1 ? pending.promise : Promise.resolve(detail(insufficientDetail(target)))
    })
    const fin = makeFin({ fetchDetail })
    const show = ref(true)
    const Host = defineComponent({
      setup: () => () =>
        h(KeepAlive, null, {
          default: () =>
            show.value
              ? h(OperationsHomePage, { role: 'administrator', api: makeOps(), financeApi: fin as unknown as FinanceApi })
              : h('div', 'other'),
        }),
    })
    const wrapper = mount(Host, { attachTo: document.body })
    mounted.push(wrapper)
    await settle()
    await openFinance(wrapper)
    await pickTarget(wrapper, 0)
    show.value = false
    await settle()
    expect(signals[0]!.aborted).toBe(true)
    pending.resolve(detail(insufficientDetail('t-a')))
    await settle()
    expect(wrapper.find('[data-testid="finance-detail"]').exists()).toBe(false)
    expect(fetchDetail).toHaveBeenCalledTimes(1)
    show.value = true
    await settle()
    expect(fetchDetail).toHaveBeenCalledTimes(2)
    expect(fetchDetail.mock.calls[1]![0]).toBe('t-a')
    expect(fin.fetchHome).not.toHaveBeenCalled()
    expect(fin.fetchTargets).toHaveBeenCalledTimes(1)
  })

  it('当前会话 401：财务详情与目标列表被清除，显示登录失效', async () => {
    const wrapper = await open(makeFin())
    await openFinance(wrapper)
    await pickTarget(wrapper, 0)
    expect(wrapper.find('[data-testid="finance-detail"]').exists()).toBe(true)
    expect(reportUnauthorized(sessionEpoch())).toBe(true)
    await nextTick()
    expect(wrapper.find('[data-testid="finance-detail"]').exists()).toBe(false)
    expect(wrapper.findAll('[data-testid="target-list"] li')).toHaveLength(0)
    expect(finText(wrapper)).toContain('登录已失效')
  })
})
