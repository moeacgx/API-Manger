import { describe, expect, it, vi } from 'vitest'
import type { ModelLine, Quote } from '@/api/catalog'
import {
  IntakeApiError,
  type IntakeApi,
  type ManualEnqueueResult,
  type TestPlan,
} from '@/api/intake'
import { blockReason, useGroupIntake } from './useGroupIntake'

const plan: TestPlan = {
  key: 'm2_manual',
  version: 1,
  executor: 'deterministic_simulation',
  rounds: 3,
  checks: ['availability'],
}

const site = { collection_state: 'collected', authorization_state: 'authorized' } as const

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
    items: created.map(([lineId, isNew]) => ({
      job: { id: `job-${lineId}`, candidate: { line_id: lineId } },
      created: isNew,
    })),
    excluded: excluded.map(([lineId, reasons]) => ({ line_id: lineId, reasons, conflicts: [] })),
  } as unknown as ManualEnqueueResult
}

function setup() {
  const createManualJobs = vi.fn<IntakeApi['createManualJobs']>()
  const intake = useGroupIntake({ api: { createManualJobs } })
  return { createManualJobs, intake }
}

describe('本组线路的可选条件', () => {
  it('未收录、未授权、未上架、报价不可比的线路都不能选，并说明原因', () => {
    expect(blockReason(line('a', '0.2'), site)).toBeNull()
    expect(blockReason(line('a', '0.2'), { ...site, collection_state: 'uncollected' })).toContain('未收录')
    expect(blockReason(line('a', '0.2'), { ...site, authorization_state: 'unconfigured' })).toContain('未授权')
    expect(blockReason(line('a', '0.2'), { ...site, authorization_state: 'expired' })).toContain('未授权')
    expect(blockReason(line('a', '0.2', false), site)).toContain('未上架')
    expect(blockReason(line('a', null), site)).toContain('报价')
  })

  it('不可选的线路不进入选择，也不会发请求', async () => {
    const { createManualJobs, intake } = setup()
    const gated = { ...site, collection_state: 'uncollected' } as const
    expect(intake.toggle(line('a', '0.2'), gated)).toBe(false)
    await intake.submit([line('a', '0.2')], gated, plan)
    expect(createManualJobs).not.toHaveBeenCalled()
  })
})

describe('本组多选试测', () => {
  it('一次请求带上所选线路，倍率上限取所选中最高的折算倍率，逐线显示结果', async () => {
    const { createManualJobs, intake } = setup()
    const lines = [line('l1', '0.2'), line('l2', '0.6'), line('l3', '0.4')]
    createManualJobs.mockResolvedValue(reply([['l1', true]], [['l2', ['multiplier_exceeded']]]))
    intake.toggle(lines[0]!, site)
    intake.toggle(lines[1]!, site)
    await intake.submit(lines, site, plan)
    expect(createManualJobs).toHaveBeenCalledTimes(1)
    expect(createManualJobs.mock.calls[0]![0]).toEqual({
      line_ids: ['l1', 'l2'],
      max_multiplier: '0.6',
      plan,
    })
    expect(intake.outcomes.value.l1).toEqual({ phase: 'accepted', created: true, jobId: 'job-l1' })
    expect(intake.outcomes.value.l2).toEqual({
      phase: 'rejected',
      reasons: ['multiplier_exceeded'],
      conflicts: [],
    })
    expect(intake.outcomes.value.l3).toBeUndefined()
  })

  it('沿用旧任务时标为已受理但不是新建；响应里没有的线路是结果未知', async () => {
    const { createManualJobs, intake } = setup()
    const lines = [line('l1', '0.2'), line('l2', '0.3')]
    createManualJobs.mockResolvedValue(reply([['l1', false]]))
    intake.toggle(lines[0]!, site)
    intake.toggle(lines[1]!, site)
    await intake.submit(lines, site, plan)
    expect(intake.outcomes.value.l1).toMatchObject({ phase: 'accepted', created: false })
    expect(intake.outcomes.value.l2).toEqual({ phase: 'unknown' })
  })

  it('网络类失败：每条都是结果未知，且不再重复提交', async () => {
    const { createManualJobs, intake } = setup()
    const lines = [line('l1', '0.2'), line('l2', '0.3')]
    createManualJobs.mockRejectedValue(new IntakeApiError('network'))
    intake.toggle(lines[0]!, site)
    intake.toggle(lines[1]!, site)
    await intake.submit(lines, site, plan)
    expect(intake.outcomes.value.l1).toEqual({ phase: 'unknown' })
    expect(intake.outcomes.value.l2).toEqual({ phase: 'unknown' })
    expect(intake.canSelect(lines[0]!, site)).toBe(false)
    expect(intake.toggle(lines[0]!, site)).toBe(false)
    await intake.submit(lines, site, plan)
    expect(createManualJobs).toHaveBeenCalledTimes(1)
  })

  it('整次请求被明确拒绝（409）：每条标为拒绝，保留原因，可改选后再提交', async () => {
    const { createManualJobs, intake } = setup()
    const lines = [line('l1', '0.2')]
    createManualJobs.mockRejectedValueOnce(new IntakeApiError('conflict', 409, '方案版本已变化'))
    intake.toggle(lines[0]!, site)
    await intake.submit(lines, site, plan)
    expect(intake.outcomes.value.l1).toMatchObject({ phase: 'rejected' })
    expect(intake.requestError.value).toBeInstanceOf(IntakeApiError)
    expect(intake.canSelect(lines[0]!, site)).toBe(true)
    createManualJobs.mockResolvedValueOnce(reply([['l1', true]]))
    intake.toggle(lines[0]!, site)
    await intake.submit(lines, site, plan)
    expect(createManualJobs).toHaveBeenCalledTimes(2)
    expect(intake.outcomes.value.l1).toMatchObject({ phase: 'accepted' })
  })

  it('已受理的线路在本次会话里锁定，不再选入第二次提交', async () => {
    const { createManualJobs, intake } = setup()
    const lines = [line('l1', '0.2'), line('l2', '0.3')]
    createManualJobs.mockResolvedValueOnce(reply([['l1', true]]))
    intake.toggle(lines[0]!, site)
    await intake.submit(lines, site, plan)
    createManualJobs.mockResolvedValueOnce(reply([['l2', true]]))
    intake.toggle(lines[0]!, site)
    intake.toggle(lines[1]!, site)
    await intake.submit(lines, site, plan)
    expect(createManualJobs.mock.calls[1]![0].line_ids).toEqual(['l2'])
  })

  it('发送中重复提交只发一个请求', async () => {
    const { createManualJobs, intake } = setup()
    const lines = [line('l1', '0.2')]
    let release: (value: ManualEnqueueResult) => void = () => {}
    createManualJobs.mockReturnValue(new Promise<ManualEnqueueResult>((resolve) => (release = resolve)))
    intake.toggle(lines[0]!, site)
    const first = intake.submit(lines, site, plan)
    await intake.submit(lines, site, plan)
    expect(intake.sending.value).toBe(true)
    release(reply([['l1', true]]))
    await first
    expect(createManualJobs).toHaveBeenCalledTimes(1)
    expect(intake.sending.value).toBe(false)
  })

  it('全选只选当前可选的线路', () => {
    const { intake } = setup()
    const lines = [line('l1', '0.2'), line('l2', null), line('l3', '0.3', false)]
    intake.selectAll(lines, site)
    expect([...intake.selected.value]).toEqual(['l1'])
  })
})
