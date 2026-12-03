import { mount } from '@vue/test-utils'
import { describe, expect, it, vi } from 'vitest'
import type { ModelLine, Quote } from '@/api/catalog'
import type { IntakeApi, ManualEnqueueResult } from '@/api/intake'
import { useGroupIntake, type GateSite } from '@/composables/useGroupIntake'
import GroupLinesPanel from './GroupLinesPanel.vue'

const authorized = { collection_state: 'collected', authorization_state: 'authorized' } as const

function quote(value: string | null): Quote {
  return {
    state: value === null ? 'unverified' : 'comparable',
    nominal_multiplier: '2',
    effective_multiplier: value,
    currency: 'CNY',
    billing_unit: 'token_reference',
    checked_at: '2026-12-01T08:00:00Z',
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

describe('本组线路面板', () => {
  it('倍率是最先看到的内容，同时显示上架状态与报价状态', () => {
    const { wrapper } = setup()
    expect(wrapper.text()).toContain('0.2×')
    expect(wrapper.text()).toContain('已上架')
    expect(wrapper.text()).toContain('可比报价')
  })

  it('不可选的线路用文字写明原因，复选框禁用', () => {
    const { wrapper } = setup({ collection_state: 'uncollected', authorization_state: 'unconfigured' })
    expect(wrapper.text()).toContain('站点未收录')
    expect(wrapper.get('[role="checkbox"]').attributes('disabled')).toBeDefined()
  })

  it('勾选两条后一次提交，逐线显示已受理与被拒绝，且不把任何结果称为同步', async () => {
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

  it('结果未知的线路写明“不要重复提交”，并不再可选', async () => {
    const { createManualJobs, wrapper } = setup()
    createManualJobs.mockRejectedValue(new Error('offline'))
    await check(wrapper, '选择 M-l1')
    await wrapper.get('button[data-action="submit-intake"]').trigger('click')
    await vi.waitFor(() => expect(wrapper.text()).toContain('结果未知'))
    expect(wrapper.text()).toContain('不要重复提交')
    expect(wrapper.get('[role="checkbox"][aria-label="选择 M-l1"]').attributes('disabled')).toBeDefined()
  })

  it('保留逐线手动试测入口，并发出 manual-intake 与 show-model', async () => {
    const { wrapper } = setup()
    await wrapper.get('[aria-label="把 M-l1 手动加入试测"]').trigger('click')
    expect(wrapper.emitted('manual-intake')![0]![0]).toMatchObject({ id: 'l1' })
    await wrapper.get('[aria-label="查看 M-l1 的全部线路"]').trigger('click')
    expect(wrapper.emitted('show-model')![0]).toEqual(['m-l1'])
  })

  it('没有选中线路时提交按钮禁用', () => {
    const { wrapper } = setup()
    expect(wrapper.get('button[data-action="submit-intake"]').attributes('disabled')).toBeDefined()
  })
})
