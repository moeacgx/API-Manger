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
      items: [{ job: { id: 'j9', candidate: { line_id: 'l1' } }, created: true }],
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
        modelKey: 'gpt-5',
      },
    })

    const buttons = wrapper.findAll('button').filter((button) => button.text().includes('加入试测'))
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
        lineId: 'l1',
        modelName: 'GPT-5',
        modelKey: 'gpt-5',
        maxMultiplier: '0.30',
        api: client as unknown as IntakeApi,
      },
      attachTo: document.body,
    })
    await flushPromises()

    expect(client.fetchLineEligibility).toHaveBeenCalledWith('l1', '0.30', expect.anything())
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

  it('执行时排除线路：不能显示已创建任务，也不发成功事件', async () => {
    const client = makeClient()
    client.fetchLineEligibility.mockResolvedValue({ eligible: true, reasons: [], effective_multiplier: '0.20' })
    client.createManualJobs.mockResolvedValue({
      items: [],
      excluded: [{ line_id: 'l1', reasons: ['site_unauthorized'], conflicts: [] }],
    })
    const wrapper = mount(ManualIntakeDialog, {
      props: {
        open: true,
        lineId: 'l1',
        modelName: 'GPT-5',
        modelKey: 'gpt-5',
        maxMultiplier: '0.20',
        api: client as unknown as IntakeApi,
      },
      attachTo: document.body,
    })
    try {
      await flushPromises()
      const enqueue = bodyButton('加入试测')
      expect(enqueue?.disabled).toBe(false)
      enqueue!.click()
      await flushPromises()
      expect(client.createManualJobs).toHaveBeenCalledTimes(1)
      const text = document.body.textContent ?? ''
      expect({
        successEvents: wrapper.emitted('enqueued')?.length ?? 0,
        claimsCreation: text.includes('已为该模型创建独立任务'),
        saysNotCreated: text.includes('没有创建任务'),
      }).toEqual({ successEvents: 0, claimsCreation: false, saysNotCreated: true })
    } finally {
      wrapper.unmount()
    }
  })
})

// 回执作用域：单线路请求只认恰好一条、带明确线路身份、且就是本次提交时 lineId 的结果。
async function enqueueWith(result: unknown) {
  const client = makeClient()
  client.fetchLineEligibility.mockResolvedValue({ eligible: true, reasons: [], effective_multiplier: '0.20' })
  client.createManualJobs.mockResolvedValue(result)
  const wrapper = mount(ManualIntakeDialog, {
    props: {
      open: true,
      lineId: 'l1',
      modelName: 'GPT-5',
      modelKey: 'gpt-5',
      maxMultiplier: '0.20',
      api: client as unknown as IntakeApi,
    },
    attachTo: document.body,
  })
  await flushPromises()
  expect(bodyButton('加入试测')?.disabled).toBe(false)
  bodyButton('加入试测')!.click()
  await flushPromises()
  const text = document.body.textContent ?? ''
  return {
    client,
    wrapper,
    text,
    verdict: {
      emitted: wrapper.emitted('enqueued')?.length ?? 0,
      created: text.includes('已为该模型创建独立任务'),
      duplicate: text.includes('没有创建重复任务'),
      excluded: text.includes('服务端排除了该线路'),
      unknown: text.includes('无法确认'),
    },
  }
}

const UNKNOWN_VERDICT = { emitted: 0, created: false, duplicate: false, excluded: false, unknown: true }
const ownJob = { id: 'j-own', candidate: { line_id: 'l1' } }
const ownExcluded = { line_id: 'l1', reasons: ['site_unauthorized'], conflicts: [] }

const unknownCases = [
  { label: '空回执', result: { items: [], excluded: [] } },
  {
    label: '另一线路的新任务',
    result: { items: [{ job: { id: 'j-o', candidate: { line_id: 'l-other' } }, created: true }], excluded: [] },
  },
  {
    label: '另一线路被排除',
    result: { items: [], excluded: [{ line_id: 'l-other', reasons: ['site_unauthorized'], conflicts: [] }] },
  },
  { label: '同线路同时创建和排除', result: { items: [{ job: ownJob, created: true }], excluded: [ownExcluded] } },
  { label: '返回任务缺少 candidate', result: { items: [{ job: { id: 'j-x' }, created: true }], excluded: [] } },
  {
    label: '返回任务缺少 line_id',
    result: { items: [{ job: { id: 'j-x', candidate: {} }, created: true }], excluded: [] },
  },
  { label: '排除项缺少 line_id', result: { items: [], excluded: [{ reasons: ['site_unauthorized'], conflicts: [] }] } },
  {
    label: '同线路重复两项',
    result: { items: [{ job: ownJob, created: true }, { job: ownJob, created: false }], excluded: [] },
  },
  {
    label: '本线加另一线路多项',
    result: {
      items: [
        { job: ownJob, created: true },
        { job: { id: 'j-o', candidate: { line_id: 'l-other' } }, created: true },
      ],
      excluded: [],
    },
  },
  { label: 'created 缺失', result: { items: [{ job: ownJob }], excluded: [] } },
  { label: 'created 不是布尔值', result: { items: [{ job: ownJob, created: 'yes' }], excluded: [] } },
]

describe('ManualIntakeDialog：回执作用域', () => {
  it.each(unknownCases)('无法确认本线结果（$label）：不宣布已建、排除或重复，也不自动重发', async ({ result }) => {
    const { client, wrapper, verdict } = await enqueueWith(result)
    try {
      expect(verdict).toEqual(UNKNOWN_VERDICT)
      expect(client.createManualJobs).toHaveBeenCalledTimes(1)
    } finally {
      wrapper.unmount()
    }
  })

  it('本线精确任务且 created=true：发一次成功事件并提示待管理员确认', async () => {
    const { wrapper, verdict, text } = await enqueueWith({ items: [{ job: ownJob, created: true }], excluded: [] })
    try {
      expect(verdict).toEqual({ emitted: 1, created: true, duplicate: false, excluded: false, unknown: false })
      expect(text).toContain('通过后只进入待管理员确认')
    } finally {
      wrapper.unmount()
    }
  })

  it('本线精确任务且 created=false：保留重复提示，不发成功事件', async () => {
    const { wrapper, verdict } = await enqueueWith({ items: [{ job: ownJob, created: false }], excluded: [] })
    try {
      expect(verdict).toEqual({ emitted: 0, created: false, duplicate: true, excluded: false, unknown: false })
    } finally {
      wrapper.unmount()
    }
  })

  it('本线精确排除项：显示原原因码与冲突，不发成功事件', async () => {
    const { wrapper, verdict, text } = await enqueueWith({
      items: [],
      excluded: [{ line_id: 'l1', reasons: ['site_unauthorized'], conflicts: ['target-a'] }],
    })
    try {
      expect(verdict).toEqual({ emitted: 0, created: false, duplicate: false, excluded: true, unknown: false })
      expect(text).toContain('没有创建任务')
      expect(text).toContain('冲突：target-a')
    } finally {
      wrapper.unmount()
    }
  })
})
