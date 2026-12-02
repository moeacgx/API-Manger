import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { LineItem } from '@/api/catalog'
import type { IntakeApi } from '@/api/intake'
import { IntakeApiError } from '@/api/intake'
import ModelLinesTable from '@/components/catalog/ModelLinesTable.vue'
import ManualIntakeDialog from '@/components/intake/ManualIntakeDialog.vue'

// 目录手动入口：按钮只把线路交给对话框；资格判断由后端返回，界面不自行推算。
function line(overrides: Partial<LineItem> = {}): LineItem {
  return {
    id: 'l1',
    model_key: 'gpt-5',
    model_name: 'GPT-5',
    listed: true,
    quote: {
      state: 'comparable',
      nominal_multiplier: '2.00',
      effective_multiplier: '0.20',
      currency: 'CNY',
      billing_unit: '1M tokens',
      checked_at: '2026-12-01T08:00:00Z',
    },
    site_id: 's1',
    site_name: 'DragonAPI',
    group_id: 'g1',
    group_name: 'Plus',
    category_key: 'codex',
    confirmed_tag_keys: ['codex_plus'],
    ...overrides,
  }
}


/** 对话框渲染在 body 的 portal 里，按文字查找按钮。 */
function bodyButton(text: string): HTMLButtonElement | undefined {
  return [...document.querySelectorAll('button')].find(
    (button) => button.textContent?.trim() === text,
  ) as HTMLButtonElement | undefined
}

function makeClient() {
  return {
    fetchRules: vi.fn(),
    fetchRule: vi.fn(),
    createRule: vi.fn(),
    updateRule: vi.fn(),
    deleteRule: vi.fn(),
    previewRule: vi.fn(),
    enqueueRule: vi.fn(),
    createManualJobs: vi.fn().mockResolvedValue({
      items: [{ job: { id: 'j9' }, created: true }],
      excluded: [],
    }),
    fetchJobs: vi.fn(),
    fetchJob: vi.fn(),
    fetchLineEligibility: vi.fn(),
  }
}

// 对话框渲染到 body 的 portal；每个用例前清掉上一个用例残留的 DOM。
afterEach(() => {
  document.body.innerHTML = ''
})

describe('目录模型行的手动加入试测', () => {
  it('每行都有入口，点击时把整条线路交给调用方', async () => {
    const wrapper = mount(ModelLinesTable, {
      props: {
        state: {
          phase: 'ready',
          items: [line(), line({ id: 'l2', model_key: 'gpt-5-mini', model_name: 'GPT-5 mini' })],
          total: 2,
          page: 1,
          limit: 25,
          error: null,
        },
        tags: [],
        hasFilters: false,
      },
    })

    const buttons = wrapper.findAll('tbody button').filter((button) => button.text().includes('加入试测'))
    expect(buttons).toHaveLength(2)

    await buttons[1]!.trigger('click')
    const emitted = wrapper.emitted('manual-intake')
    expect(emitted).toHaveLength(1)
    expect((emitted![0]![0] as LineItem).id).toBe('l2')
    wrapper.unmount()
  })
})

describe('ManualIntakeDialog：资格检查与入队', () => {
  it('资格不通过时禁用入队，并逐条显示后端原因', async () => {
    const client = makeClient()
    client.fetchLineEligibility.mockResolvedValue({
      eligible: false,
      reasons: ['site_uncollected', 'multiplier_exceeded'],
      effective_multiplier: '0.42',
    })

    const wrapper = mount(ManualIntakeDialog, {
      props: {
        open: true,
        token: 'token',
        lineId: 'l1',
        modelName: 'GPT-5',
        modelKey: 'gpt-5',
        maxMultiplier: '0.30',
        api: client as unknown as IntakeApi,
      },
      attachTo: document.body,
    })
    await flushPromises()

    expect(client.fetchLineEligibility).toHaveBeenCalledWith('l1', '0.30', 'token', expect.anything())
    const text = document.body.textContent ?? ''
    expect(text).toContain('不符合入队条件')
    expect(text).toContain('站点未收录')
    expect(text).toContain('超出倍率上限')

    const enqueue = bodyButton('加入试测')
    expect(enqueue?.disabled).toBe(true)
    enqueue!.click()
    expect(client.createManualJobs).not.toHaveBeenCalled()
    wrapper.unmount()
  })

  it('资格通过后按线路、上限与完整方案入队，并提示仍待管理员确认', async () => {
    const client = makeClient()
    client.fetchLineEligibility.mockResolvedValue({
      eligible: true,
      reasons: [],
      effective_multiplier: '0.20',
    })

    const wrapper = mount(ManualIntakeDialog, {
      props: {
        open: true,
        token: 'token',
        lineId: 'l1',
        modelName: 'GPT-5',
        modelKey: 'gpt-5',
        maxMultiplier: '0.30',
        api: client as unknown as IntakeApi,
      },
      attachTo: document.body,
    })
    await flushPromises()

    const enqueue = bodyButton('加入试测')
    expect(enqueue?.disabled).toBe(false)
    enqueue!.click()
    await flushPromises()

    expect(client.createManualJobs).toHaveBeenCalledWith(
      {
        line_ids: ['l1'],
        max_multiplier: '0.30',
        plan: expect.objectContaining({
          key: 'm1_simulation',
          rounds: 3,
          executor: 'deterministic_simulation',
        }),
      },
      'token',
    )
    expect(wrapper.emitted('enqueued')).toHaveLength(1)
    expect(document.body.textContent ?? '').toContain('通过后只进入待管理员确认')
    wrapper.unmount()
  })

  it('缺少倍率上限时不入队，提示补齐上限口径', async () => {
    const client = makeClient()
    client.fetchLineEligibility.mockResolvedValue({
      eligible: true,
      reasons: [],
      effective_multiplier: '0.20',
    })

    const wrapper = mount(ManualIntakeDialog, {
      props: {
        open: true,
        token: 'token',
        lineId: 'l1',
        modelName: 'GPT-5',
        modelKey: 'gpt-5',
        maxMultiplier: null,
        api: client as unknown as IntakeApi,
      },
      attachTo: document.body,
    })
    await flushPromises()

    expect(document.body.textContent ?? '').toContain('缺少倍率上限')
    const enqueue = bodyButton('加入试测')
    expect(enqueue?.disabled).toBe(true)
    wrapper.unmount()
  })

  it('轮数超出 1–20 时阻止入队并说明原因', async () => {
    const client = makeClient()
    client.fetchLineEligibility.mockResolvedValue({
      eligible: true,
      reasons: [],
      effective_multiplier: '0.20',
    })

    const wrapper = mount(ManualIntakeDialog, {
      props: {
        open: true,
        token: 'token',
        lineId: 'l1',
        modelName: 'GPT-5',
        modelKey: 'gpt-5',
        maxMultiplier: '0.30',
        api: client as unknown as IntakeApi,
      },
      attachTo: document.body,
    })
    await flushPromises()

    const rounds = document.querySelector<HTMLInputElement>('#manual-plan-rounds')!
    rounds.value = '99'
    rounds.dispatchEvent(new Event('input'))
    bodyButton('加入试测')!.click()
    await flushPromises()

    expect(client.createManualJobs).not.toHaveBeenCalled()
    expect(document.body.textContent ?? '').toContain('轮数必须是 1–20 的整数')
    wrapper.unmount()
  })

  it('资格检查失败显示错误说明，不显示可入队状态', async () => {
    const client = makeClient()
    client.fetchLineEligibility.mockRejectedValue(new IntakeApiError('network'))

    const wrapper = mount(ManualIntakeDialog, {
      props: {
        open: true,
        token: 'token',
        lineId: 'l1',
        modelName: 'GPT-5',
        modelKey: 'gpt-5',
        maxMultiplier: '0.30',
        api: client as unknown as IntakeApi,
      },
      attachTo: document.body,
    })
    await flushPromises()

    const text = document.body.textContent ?? ''
    expect(text).toContain('无法连接后端')
    expect(text).not.toContain('资格检查通过')
    wrapper.unmount()
  })
})
