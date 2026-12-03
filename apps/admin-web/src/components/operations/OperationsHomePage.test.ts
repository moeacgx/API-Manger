import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { OperationsApiError, type OperationsApi, type OperationsHome, type ScopeChoice } from '@/api/operations'
import { homePayload, job, pending, saved } from '@/api/operations-fixtures'
import OperationsHomePage from './OperationsHomePage.vue'

// 组件回归：进入只读范围、显式选择后才读首页；有界扫描不冒充总数；
// 截断/无权限/未知上新如实显示；内部导航只发事件；角色变化清空旧数据。

const A: ScopeChoice = { category_key: 'codex', model_key: 'model-a' }
const B: ScopeChoice = { category_key: 'claude', model_key: 'model-b' }

function makeApi(over: Partial<OperationsApi> = {}): OperationsApi {
  return {
    fetchChoices: vi.fn(async () => ({ choices: [A, B], page: 1, hasMore: false })),
    fetchHome: vi.fn(async () => homePayload() as unknown as OperationsHome),
    ...over,
  }
}

let wrappers: VueWrapper[] = []

async function open(api: OperationsApi, role = 'administrator') {
  const wrapper = mount(OperationsHomePage, { props: { role, api }, attachTo: document.body })
  wrappers.push(wrapper)
  await flushPromises()
  return wrapper
}

async function pick(wrapper: VueWrapper, model: string) {
  await wrapper.find('button[data-model="' + model + '"]').trigger('click')
  await flushPromises()
}

function text(wrapper: VueWrapper): string {
  return wrapper.text().replace(/\s+/g, ' ')
}

afterEach(() => {
  for (const wrapper of wrappers) wrapper.unmount()
  wrappers = []
  document.body.innerHTML = ''
})

describe('运营首页页面', () => {
  it('进入只读取范围列表，选择前不读取首页数据', async () => {
    const api = makeApi()
    const wrapper = await open(api)
    expect(api.fetchChoices).toHaveBeenCalledTimes(1)
    expect(api.fetchHome).not.toHaveBeenCalled()
    expect(wrapper.find('[data-testid="ops-select-prompt"]').exists()).toBe(true)
    expect(wrapper.findAll('ul[aria-label="可选范围"] button')).toHaveLength(2)
  })

  it('显式选择后用精确的用途与模型读取，并按口径展示', async () => {
    const api = makeApi()
    const wrapper = await open(api)
    await pick(wrapper, 'model-a')
    expect(api.fetchHome).toHaveBeenCalledTimes(1)
    expect(vi.mocked(api.fetchHome).mock.calls[0]![0]).toEqual(A)
    const body = text(wrapper)
    expect(body).toMatch(/检查了 4 条候选/)
    expect(body).toMatch(/1 条可以打开复核/)
    expect(body).toMatch(/3 条被省略/)
    expect(wrapper.find('[data-state="minimum"]').text()).toContain('0.2×')
    const identity = wrapper.find('[data-testid="ops-price-identity"]').text()
    expect(identity).toContain('CNY')
    expect(identity).toContain('token_reference')
    expect(body).toContain('这是目录报价，不是财务实付')
    expect(wrapper.find('button[data-model="model-a"]').attributes('aria-pressed')).toBe('true')
  })

  it('最近上新如实显示不可用，不伪造列表或数量', async () => {
    const wrapper = await open(makeApi())
    await pick(wrapper, 'model-a')
    const recent = wrapper.find('[data-testid="ops-recent"]')
    expect(recent.find('[data-state="unavailable"]').exists()).toBe(true)
    expect(recent.text()).toContain('暂不可用')
    expect(recent.text()).toContain('历史覆盖未知')
    expect(recent.findAll('li')).toHaveLength(0)
  })

  it('待复核截断时说明还有未检查的任务，不声称总数', async () => {
    const capped = pending({ truncated: true, scanned: 50, omitted: 0, items: [job()] })
    const fetchHome = vi.fn(async () => homePayload({ pending_approvals: capped }) as unknown as OperationsHome)
    const wrapper = await open(makeApi({ fetchHome }))
    await pick(wrapper, 'model-a')
    expect(wrapper.find('[data-state="truncated"]').text()).toContain('仍可能有没有检查到的待审批任务')
    expect(text(wrapper)).toContain('不是待办总数')
  })

  it('审批无权限不是“没有待办”', async () => {
    const denied = pending({ state: 'forbidden', items: [], scanned: 0, omitted: 0, reason: null })
    const fetchHome = vi.fn(async () => homePayload({ pending_approvals: denied }) as unknown as OperationsHome)
    const wrapper = await open(makeApi({ fetchHome }))
    await pick(wrapper, 'model-a')
    expect(wrapper.find('[data-state="forbidden"]').text()).toContain('没有审批绑定权限')
    expect(wrapper.find('[data-state="no-items"]').exists()).toBe(false)
  })

  it('价格范围被截断时不给最低倍率，没有可比报价时不写成 0', async () => {
    const cappedSaved = saved({ scanned: 200, comparable: 150, excluded: 50, truncated: true, scope_complete: false, minimum_comparable: null })
    const fetchHome = vi.fn(async () => homePayload({ saved_site_groups: cappedSaved }) as unknown as OperationsHome)
    const wrapper = await open(makeApi({ fetchHome }))
    await pick(wrapper, 'model-a')
    expect(wrapper.find('[data-state="minimum"]').exists()).toBe(false)
    expect(wrapper.find('[data-state="truncated"]').exists()).toBe(true)
    expect(text(wrapper)).toContain('不给出最低倍率')
    const none = saved({ scanned: 3, comparable: 0, excluded: 3, minimum_comparable: null })
    fetchHome.mockResolvedValueOnce(homePayload({ saved_site_groups: none }) as unknown as OperationsHome)
    await wrapper.find('button[data-testid="ops-open-finance"]').exists()
    await wrapper.findAll('button').find((b) => b.text().includes('重新读取') && !b.text().includes('范围'))!.trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-state="none"]').text()).toContain('不等于价格为 0')
  })

  it('内部链接只发出导航事件：入库与财务核对', async () => {
    const wrapper = await open(makeApi())
    await pick(wrapper, 'model-a')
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
    await pick(wrapper, 'model-a')
    expect(wrapper.find('[data-testid="ops-denied"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="ops-pending"]').exists()).toBe(false)
    await pick(wrapper, 'model-b')
    expect(wrapper.find('[data-testid="ops-error"]').text()).toContain('服务暂时不可用')
    expect(wrapper.findAll('ul[aria-label="可选范围"] button')).toHaveLength(2)
  })

  it('角色变化作废旧数据并重新读取范围', async () => {
    const api = makeApi()
    const wrapper = await open(api, 'administrator')
    await pick(wrapper, 'model-a')
    expect(wrapper.find('[data-testid="ops-pending"]').exists()).toBe(true)
    await wrapper.setProps({ role: 'reader' })
    await flushPromises()
    expect(api.fetchChoices).toHaveBeenCalledTimes(2)
    expect(wrapper.find('[data-testid="ops-pending"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="ops-select-prompt"]').exists()).toBe(true)
    expect(api.fetchHome).toHaveBeenCalledTimes(1)
  })

  it('键盘与窄屏：范围项是原生按钮、触达高度足够，布局不固定宽度', async () => {
    const wrapper = await open(makeApi())
    const button = wrapper.find('button[data-model="model-a"]')
    expect(button.element.tagName).toBe('BUTTON')
    expect(button.attributes('type')).toBe('button')
    expect(button.classes()).toContain('min-h-11')
    expect(button.classes()).toContain('w-full')
    expect(wrapper.find('[data-testid="operations-home"] .grid').classes().join(' ')).toContain('md:grid-cols-')
  })
})
