import { mount } from '@vue/test-utils'
import { describe, expect, it, vi } from 'vitest'
import type { ModelLine, Quote } from '@/api/catalog'
import type { IntakeApi, ManualEnqueueResult } from '@/api/intake'
import { useGroupIntake, type GateSite } from '@/composables/useGroupIntake'
import GroupLinesPanel from './GroupLinesPanel.vue'

const authorized = { collection_state: 'collected', authorization_state: 'authorized' } as const

function quote(value: string | null, over: Partial<Quote> = {}): Quote {
  return {
    state: value === null ? 'unverified' : 'comparable',
    nominal_multiplier: '2',
    effective_multiplier: value,
    currency: 'CNY',
    billing_unit: 'token_reference',
    checked_at: '2026-12-01T08:00:00Z',
    ...over,
  }
}

function line(id: string, value: string | null, listed = true): ModelLine {
  return { id, model_key: `m-${id}`, model_name: `M-${id}`, listed, quote: quote(value) }
}

function reply(created: [string, boolean][], excluded: [string, string[]][] = []): ManualEnqueueResult {
  return {
    items: created.map(([lineId, isNew]) => ({ job: { id: `job-${lineId}`, candidate: { line_id: lineId } }, created: isNew })),
    excluded: excluded.map(([lineId, reasons]) => ({ line_id: lineId, reasons, conflicts: [] })),
  } as unknown as ManualEnqueueResult
}

function setup(site: GateSite = authorized, lines: ModelLine[] = [line('l1', '0.2'), line('l2', '0.4')]) {
  const createManualJobs = vi.fn<IntakeApi['createManualJobs']>()
  const intake = useGroupIntake({ api: { createManualJobs } })
  const wrapper = mount(GroupLinesPanel, { props: { lines, site, intake } })
  return { createManualJobs, wrapper }
}

async function check(wrapper: ReturnType<typeof setup>['wrapper'], name: string) {
  await wrapper.get(`[role="checkbox"][aria-label="${name}"]`).trigger('click')
}

describe('分组模型面板', () => {
  it('模型名与折算倍率先说，倍率在同一行，计价上下文紧随其后', () => {
    const { wrapper } = setup()
    const text = wrapper.text()
    expect(text).toContain('模型（2）')
    expect(text).toContain('M-l1')
    expect(text).toContain('0.2×')
    expect(text).toContain('标称 2× · CNY · token_reference')
  })

  it('模型排成紧凑行：每个模型在列表里只占一个分隔行，不再套卡片', () => {
    const { wrapper } = setup()
    const rows = wrapper.findAll('ul > li')
    expect(rows).toHaveLength(2)
    expect(rows[0]!.classes()).toContain('py-2.5')
    expect(wrapper.findAll('ul > li > div > div').length).toBeGreaterThan(0)
    expect(wrapper.html()).not.toContain('rounded-lg border')
  })

  it('弱化内部键与「可比报价」这类重复词，但保留未上架和试测阻断原因', () => {
    const { wrapper } = setup(authorized, [line('l1', '0.2', false), line('l2', null)])
    const text = wrapper.text()
    // 内部键不再是独立的一行：只作窄屏以外的小字提示，且截断。
    const keyHints = wrapper.findAll('.font-mono')
    expect(keyHints).toHaveLength(2)
    expect(keyHints[0]!.classes()).toEqual(
      expect.arrayContaining(['hidden', 'sm:inline', 'truncate']),
    )
    expect(wrapper.find('p.font-mono').exists()).toBe(false)
    expect(text).not.toContain('可比报价')
    expect(text).toContain('未上架')
    expect(text).toContain('报价待核对')
  })

  it('不可选的模型用文字写明原因，复选框禁用', () => {
    const { wrapper } = setup({ collection_state: 'uncollected', authorization_state: 'unconfigured' })
    expect(wrapper.text()).toContain('站点未收录')
    expect(wrapper.get('[role="checkbox"]').attributes('disabled')).toBeDefined()
  })

  it('勾选两个模型后一次提交，逐条显示已受理与被拒绝，且不把任何结果称为同步', async () => {
    const { createManualJobs, wrapper } = setup()
    createManualJobs.mockResolvedValue(reply([['l1', true]], [['l2', ['multiplier_exceeded']]]))
    await check(wrapper, '选择 M-l1')
    await check(wrapper, '选择 M-l2')
    expect(wrapper.get('button[data-action="submit-intake"]').text()).toContain('2')
    await wrapper.get('button[data-action="submit-intake"]').trigger('click')
    await vi.waitFor(() => expect(wrapper.text()).toContain('已受理'))
    expect(createManualJobs).toHaveBeenCalledTimes(1)
    expect(wrapper.text()).toContain('新建任务')
    expect(wrapper.text()).toContain('超出倍率上限')
    expect(wrapper.text()).not.toContain('已同步')
  })

  it('结果未知的模型写明“不要重复提交”，并不再可选', async () => {
    const { createManualJobs, wrapper } = setup()
    createManualJobs.mockRejectedValue(new Error('offline'))
    await check(wrapper, '选择 M-l1')
    await wrapper.get('button[data-action="submit-intake"]').trigger('click')
    await vi.waitFor(() => expect(wrapper.text()).toContain('结果未知'))
    expect(wrapper.text()).toContain('不要重复提交')
    expect(wrapper.get('[role="checkbox"][aria-label="选择 M-l1"]').attributes('disabled')).toBeDefined()
  })

  it('保留逐条手动试测入口，并发出 manual-intake 与 show-model', async () => {
    const { wrapper } = setup()
    await wrapper.get('[aria-label="把 M-l1 手动加入试测"]').trigger('click')
    expect(wrapper.emitted('manual-intake')![0]![0]).toMatchObject({ id: 'l1' })
    await wrapper.get('[aria-label="查看 M-l1 的分组"]').trigger('click')
    expect(wrapper.emitted('show-model')![0]).toEqual(['m-l1'])
  })

  it('按新的界面说法给出可访问名称：模型、分组与编辑入口', () => {
    const { wrapper } = setup()
    expect(wrapper.text()).toContain('单独试测')
    expect(wrapper.text()).toContain('查看该模型的分组')
    expect(wrapper.find('[aria-label="编辑线路资料：M-l1"]').exists()).toBe(false)
  })

  it('管理员才看到编辑模型资料的入口', () => {
    const { wrapper } = setup()
    const intake = useGroupIntake({ api: { createManualJobs: vi.fn() } })
    const withAdmin = mount(GroupLinesPanel, {
      props: { lines: [line('l1', '0.2')], site: authorized, intake, canEditMetadata: true },
    })
    expect(withAdmin.get('[aria-label="编辑线路资料：M-l1"]').text()).toContain('编辑模型资料')
    expect(wrapper.find('[aria-label="编辑线路资料：M-l1"]').exists()).toBe(false)
  })

  it('没有选中模型时提交按钮禁用', () => {
    const { wrapper } = setup()
    expect(wrapper.get('button[data-action="submit-intake"]').attributes('disabled')).toBeDefined()
  })

  it('没有模型时说明该分组还没有记录模型', () => {
    const { wrapper } = setup(authorized, [])
    expect(wrapper.text()).toContain('这个分组还没有记录模型')
    expect(wrapper.find('button[data-action="submit-intake"]').exists()).toBe(false)
  })
})
