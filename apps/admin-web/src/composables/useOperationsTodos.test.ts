import { flushPromises } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { Candidate, IntakeApi, IntakeJob } from '@/api/intake'
import type { PendingJob } from '@/api/operations'
import { reportUnauthorized, sessionEpoch } from '@/api/session-guard'
import { useOperationsTodos, verifyTodoDetail } from './useOperationsTodos'

// 待办详情加载：只读前 N 条；逐项核对 job/线路/规则版本与状态；会话变化与重新读取作废旧响应。

function item(overrides: Partial<PendingJob> = {}): PendingJob {
  return {
    job_id: 'job-1',
    rule_id: 'rule-1',
    rule_version: 2,
    instance_id: 7,
    line_id: 'line-1',
    state: 'ready_to_review',
    provenance: 'simulated_rule_preflight',
    ...overrides,
  }
}

function job(overrides: Omit<Partial<IntakeJob>, 'candidate'> & { candidate?: Partial<Candidate> } = {}): IntakeJob {
  const { candidate, ...rest } = overrides
  return {
    id: 'job-1',
    source: 'rule',
    rule_id: 'rule-1',
    rule_version: 2,
    rule_snapshot: null,
    candidate: {
      line_id: 'line-1',
      site_id: 'site-1',
      group_id: 'group-1',
      model_key: 'm',
      model_name: 'M',
      site_name: 'S',
      group_name: 'G',
      ...(candidate ?? {}),
    },
    max_multiplier: '0.3',
    effective_multiplier: '0.2',
    plan: { key: 'm1_simulation', version: 1, executor: 'deterministic_simulation', rounds: 3, checks: ['availability'] },
    created_at: null,
    status: 'passed_pending_confirmation',
    completed_rounds: 3,
    reasons: [],
    conflicts: [],
    simulated: true,
    label: null,
    evidence: [],
    ...rest,
  }
}

function itemAt(i: number, overrides: Partial<PendingJob> = {}): PendingJob {
  return item({ job_id: `job-${i}`, line_id: `line-${i}`, rule_id: `rule-${i}`, rule_version: i + 1, ...overrides })
}

function jobAt(i: number, overrides: Omit<Partial<IntakeJob>, 'candidate'> & { candidate?: Partial<Candidate> } = {}): IntakeJob {
  return job({
    id: `job-${i}`,
    rule_id: `rule-${i}`,
    rule_version: i + 1,
    candidate: {
      line_id: `line-${i}`,
      model_name: `Model ${i}`,
      site_name: `Site ${i}`,
      group_name: `Group ${i}`,
    },
    ...overrides,
  })
}

const live: Array<{ stop: () => void }> = []
function create(api: Pick<IntakeApi, 'fetchJob'>) {
  const c = useOperationsTodos({ api, maxItems: 5 })
  live.push(c)
  return c
}

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

afterEach(() => {
  for (const c of live.splice(0)) c.stop()
})

describe('待办详情加载', () => {
  it('只对首屏前 5 条读取详情，其余条目不读', async () => {
    const fetchJob = vi.fn(async (id: string) => jobAt(Number(id.split('-')[1])))
    const c = create({ fetchJob })
    const items = Array.from({ length: 8 }, (_, i) => itemAt(i))
    c.load(items)
    await flushPromises()
    expect(fetchJob).toHaveBeenCalledTimes(5)
    expect(Object.keys(c.details.value)).toHaveLength(5)
    expect(c.details.value['job-0']?.phase).toBe('ready')
    expect(c.details.value['job-0']?.job?.candidate.model_name).toBe('Model 0')
    expect(c.details.value['job-5']).toBeUndefined()
  })

  it('详情与待办不一致时按无法核对处理，不保留名称', async () => {
    const fetchJob = vi.fn(async () => jobAt(0, { candidate: { line_id: 'other-line' } }))
    const c = create({ fetchJob })
    c.load([itemAt(0)])
    await flushPromises()
    expect(c.details.value['job-0']?.phase).toBe('mismatch')
    expect(c.details.value['job-0']?.job).toBeNull()
  })

  it('任务已不在“模拟通过、待人工确认”时也按无法核对处理', async () => {
    const fetchJob = vi.fn(async () => jobAt(0, { status: 'failed' }))
    const c = create({ fetchJob })
    c.load([itemAt(0)])
    await flushPromises()
    expect(c.details.value['job-0']?.phase).toBe('mismatch')
  })

  it('读取失败记为 error，不显示任务内容', async () => {
    const fetchJob = vi.fn(async () => {
      throw new Error('boom')
    })
    const c = create({ fetchJob })
    c.load([itemAt(0)])
    await flushPromises()
    expect(c.details.value['job-0']?.phase).toBe('error')
    expect(c.details.value['job-0']?.job).toBeNull()
  })

  it('重新 load 会作废上一轮晚到的响应', async () => {
    const first = deferred<IntakeJob>()
    const second = deferred<IntakeJob>()
    const fetchJob = vi.fn().mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise)
    const c = create({ fetchJob } as Pick<IntakeApi, 'fetchJob'>)
    c.load([itemAt(0)])
    c.load([itemAt(1)])
    first.resolve(jobAt(0))
    await flushPromises()
    expect(c.details.value['job-0']).toBeUndefined()
    second.resolve(jobAt(1))
    await flushPromises()
    expect(c.details.value['job-1']?.phase).toBe('ready')
  })

  it('会话变化清空结果，晚到的响应不写入', async () => {
    const d = deferred<IntakeJob>()
    const fetchJob = vi.fn(() => d.promise)
    const c = create({ fetchJob } as Pick<IntakeApi, 'fetchJob'>)
    c.load([itemAt(0)])
    expect(c.details.value['job-0']?.phase).toBe('loading')
    reportUnauthorized(sessionEpoch())
    expect(c.details.value).toEqual({})
    d.resolve(jobAt(0))
    await flushPromises()
    expect(c.details.value).toEqual({})
  })
})

describe('verifyTodoDetail', () => {
  it('校验 job_id、线路、规则版本与通过状态', () => {
    expect(verifyTodoDetail(itemAt(0), jobAt(0))).toBe(true)
    expect(verifyTodoDetail(itemAt(0), jobAt(0, { id: 'other' }))).toBe(false)
    expect(verifyTodoDetail(itemAt(0), jobAt(0, { candidate: { line_id: 'x' } }))).toBe(false)
    expect(verifyTodoDetail(itemAt(0), jobAt(0, { rule_version: 99 }))).toBe(false)
    expect(verifyTodoDetail(itemAt(0), jobAt(0, { status: 'running' }))).toBe(false)
  })
})
