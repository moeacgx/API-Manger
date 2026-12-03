import { flushPromises } from '@vue/test-utils'
import { describe, expect, it, vi } from 'vitest'
import type {
  ApprovalView,
  IntakeApi,
  IntakeJob,
  PageResult,
} from '@/api/intake'
import { IntakeApiError } from '@/api/intake'
import { sessionEpoch } from '@/api/session-guard'
import { useIntake } from './useIntake'

// 审批交互约束：
// - 读取只由显式调用触发；展开/刷新从不预取。
// - 决定只给第一条未决定的已载入合格任务；manual/未达标/非候选一律不写。
// - 回执必须匹配任务、结果版本与决定；否则保持“结果不明”。
// - GET 只显示当前事实，不能把之前的 POST 洗成成功。

const PLAN = {
  key: 'm1_simulation',
  version: 1,
  executor: 'deterministic_simulation',
  rounds: 1,
  checks: ['availability'] as ('availability' | 'text_authenticity' | 'image')[],
}

function snapshot(target = { instance_id: 'demo-instance', group_id: 'g-plus' }) {
  return {
    id: 'r1',
    version: 4,
    deleted: false,
    name: 'Codex Plus 入库',
    enabled: true,
    tag_keys: ['codex_plus'],
    match_mode: 'any',
    allow_suggested_tags: false,
    max_multiplier: '0.30',
    plan: PLAN,
    target,
  }
}

function job(overrides: Partial<IntakeJob> = {}): IntakeJob {
  return {
    id: 'j1',
    source: 'rule',
    rule_id: 'r1',
    rule_version: 4,
    rule_snapshot: snapshot(),
    candidate: {
      line_id: 'l1',
      site_id: 's1',
      group_id: 'g1',
      model_key: 'simulation/pass',
      model_name: 'GPT-5',
      site_name: 'DragonAPI',
      group_name: 'Plus',
    },
    max_multiplier: '0.30',
    effective_multiplier: '0.20',
    plan: PLAN,
    created_at: '2026-12-01T08:00:00Z',
    status: 'passed_pending_confirmation',
    completed_rounds: 1,
    reasons: [],
    conflicts: [],
    simulated: true,
    label: '模拟执行结果',
    evidence: [],
    ...overrides,
  }
}

function page<T>(items: T[]): PageResult<T> {
  return { items, total: items.length, page: 1, limit: 25 }
}

function approval(overrides: Partial<ApprovalView> = {}): ApprovalView {
  return {
    job_id: 'j1',
    version: 3,
    decision: null,
    simulated: true,
    task: null,
    audit: [],
    binding_audit: [],
    ...overrides,
  }
}

function makeApi() {
  return {
    fetchRules: vi.fn(),
    fetchRule: vi.fn(),
    createRule: vi.fn(),
    updateRule: vi.fn(),
    deleteRule: vi.fn(),
    previewRule: vi.fn(),
    enqueueRule: vi.fn(),
    fetchExecution: vi.fn(),
    fetchExecutionItems: vi.fn(),
    createManualJobs: vi.fn(),
    fetchJobs: vi.fn(),
    fetchJob: vi.fn(),
    fetchApproval: vi.fn(),
    decideApproval: vi.fn(),
    fetchLineEligibility: vi.fn(),
  }
}

function apiWithDefaults() {
  const api = makeApi()
  api.fetchRules.mockResolvedValue({ items: [] })
  api.fetchJobs.mockResolvedValue(page([job(), job({ id: 'j2' })]))
  api.fetchJob.mockResolvedValue(job())
  return api
}

function asApi(api: ReturnType<typeof makeApi>): IntakeApi {
  return api as unknown as IntakeApi
}

async function readyIntake(api: ReturnType<typeof makeApi>) {
  const intake = useIntake({ api: asApi(api), autoLoad: false })
  await intake.reload()
  await flushPromises()
  return intake
}

describe('useIntake 审批：显式读取与候选', () => {
  it('展开详情与刷新队列都不会预取审批', async () => {
    const api = apiWithDefaults()
    const intake = await readyIntake(api)

    await intake.loadJob('j1')
    await flushPromises()

    expect(api.fetchApproval).not.toHaveBeenCalled()
    expect(api.decideApproval).not.toHaveBeenCalled()
    expect(intake.approvalByJob.value.j1).toBeUndefined()
  })

  it('显式读取后保存视图；候选只在第一条未决定任务载入后出现', async () => {
    const api = apiWithDefaults()
    api.fetchApproval.mockResolvedValue(approval())
    const intake = await readyIntake(api)

    expect(intake.approvalCandidateId.value).toBeNull()
    await intake.loadApproval('j1')
    await flushPromises()

    expect(api.fetchApproval).toHaveBeenCalledWith('j1', expect.anything())
    expect(intake.approvalByJob.value.j1?.phase).toBe('ready')
    expect(intake.approvalByJob.value.j1?.view?.version).toBe(3)
    expect(intake.approvalCandidateId.value).toBe('j1')
  })

  it('手动任务不读取审批；未达标任务可读但不成为决定候选', async () => {
    const api = apiWithDefaults()
    const manual = job({ id: 'm1', source: 'manual' })
    const failed = job({ id: 'f1', status: 'failed' })
    api.fetchJobs.mockResolvedValue(page([manual, failed, job()]))
    api.fetchApproval.mockResolvedValue(approval({ job_id: 'f1', decision: null }))
    const intake = await readyIntake(api)

    await intake.loadApproval('m1')
    await flushPromises()
    expect(api.fetchApproval).not.toHaveBeenCalled()

    await intake.loadApproval('f1')
    await flushPromises()
    expect(intake.approvalByJob.value.f1?.phase).toBe('ready')
    expect(intake.approvalCandidateId.value).toBeNull()
  })

  it('job_id 不匹配的响应不能写进该任务面板', async () => {
    const api = apiWithDefaults()
    api.fetchApproval.mockResolvedValue(approval({ job_id: 'j2' }))
    const intake = await readyIntake(api)

    await intake.loadApproval('j1')
    await flushPromises()

    expect(intake.approvalByJob.value.j1?.phase).toBe('error')
    expect((intake.approvalByJob.value.j1?.error as IntakeApiError).kind).toBe(
      'invalid_response',
    )
    expect(intake.approvalByJob.value.j1?.view).toBeNull()
  })

  it('已决定的第一条任务被跳过；下一条必须显式读取后才成为候选', async () => {
    const api = apiWithDefaults()
    api.fetchApproval
      .mockResolvedValueOnce(approval({ job_id: 'j1', decision: 'approve', version: 4 }))
      .mockResolvedValueOnce(approval({ job_id: 'j2', decision: null, version: 0 }))
    const intake = await readyIntake(api)

    await intake.loadApproval('j1')
    await flushPromises()
    expect(intake.approvalCandidateId.value).toBeNull()

    await intake.loadApproval('j2')
    await flushPromises()
    expect(intake.approvalCandidateId.value).toBe('j2')
  })
})

describe('useIntake 审批：提交守卫与回执', () => {
  it('未读取审批时拒绝提交，不发写请求', async () => {
    const api = apiWithDefaults()
    const intake = await readyIntake(api)

    const result = await intake.decideApproval('j1', 'approve')

    expect(result.ok).toBe(false)
    expect(api.decideApproval).not.toHaveBeenCalled()
  })

  it('非候选或手动任务拒绝提交', async () => {
    const api = apiWithDefaults()
    const manual = job({ id: 'm1', source: 'manual' })
    api.fetchJobs.mockResolvedValue(page([manual, job(), job({ id: 'j2' })]))
    api.fetchApproval.mockResolvedValue(approval())
    const intake = await readyIntake(api)

    // j1 与 j2 的审批都载入：只有第一条未决定的 j1 是候选。
    await intake.loadApproval('j1')
    await flushPromises()
    await intake.loadApproval('j2')
    await flushPromises()
    expect(intake.approvalCandidateId.value).toBe('j1')

    await intake.decideApproval('m1', 'approve')
    await intake.decideApproval('j2', 'approve')
    expect(api.decideApproval).not.toHaveBeenCalled()
  })

  it('确认框捕获的版本与当前视图不一致时拒绝提交', async () => {
    const api = apiWithDefaults()
    api.fetchApproval.mockResolvedValue(approval({ version: 3, decision: null }))
    const intake = await readyIntake(api)
    await intake.loadApproval('j1')
    await flushPromises()

    const result = await intake.decideApproval('j1', 'approve', 2)

    expect(result.ok).toBe(false)
    expect(api.decideApproval).not.toHaveBeenCalled()
  })

  it('成功回执必须匹配任务、结果版本和决定', async () => {
    const api = apiWithDefaults()
    api.fetchApproval.mockResolvedValue(approval({ version: 3, decision: null }))
    api.decideApproval.mockResolvedValue(
      approval({ job_id: 'j1', version: 4, decision: 'approve' }),
    )
    const intake = await readyIntake(api)
    await intake.loadApproval('j1')
    await flushPromises()

    const result = await intake.decideApproval('j1', 'approve', 3)
    await flushPromises()

    expect(api.decideApproval).toHaveBeenCalledWith('j1', {
      expected_version: 3,
      decision: 'approve',
    })
    expect(result.ok).toBe(true)
    expect(intake.approvalByJob.value.j1?.submission?.phase).toBe('accepted')
    expect(intake.approvalByJob.value.j1?.view?.version).toBe(4)
    expect(intake.approvalByJob.value.j1?.view?.decision).toBe('approve')
  })

  it.each([
    ['结果版本没前进', approval({ version: 3, decision: 'approve' })],
    ['决定不一致', approval({ version: 4, decision: 'reject' })],
    ['任务不一致', approval({ job_id: 'j2', version: 4, decision: 'approve' })],
    ['非模拟回执', approval({ version: 4, decision: 'approve', simulated: false })],
  ])('%s 时保持结果不明，不当作成功', async (_label, receipt) => {
    const api = apiWithDefaults()
    api.fetchApproval.mockResolvedValue(approval({ version: 3, decision: null }))
    api.decideApproval.mockResolvedValue(receipt)
    const intake = await readyIntake(api)
    await intake.loadApproval('j1')
    await flushPromises()

    const result = await intake.decideApproval('j1', 'approve')
    await flushPromises()

    expect(result.ok).toBe(false)
    expect(api.decideApproval).toHaveBeenCalledTimes(1)
    expect(intake.approvalByJob.value.j1?.submission?.phase).toBe('unknown')
    expect(intake.approvalByJob.value.j1?.submission?.decision).toBe('approve')
  })

  it('409 与 403 是确定拒绝；403 不结束会话', async () => {
    const api = apiWithDefaults()
    api.fetchApproval.mockResolvedValue(approval({ version: 3, decision: null }))
    const intake = await readyIntake(api)
    await intake.loadApproval('j1')
    await flushPromises()

    const epoch = sessionEpoch()
    api.decideApproval.mockRejectedValueOnce(new IntakeApiError('conflict', 409))
    await intake.decideApproval('j1', 'approve')
    await flushPromises()
    expect(intake.approvalByJob.value.j1?.submission?.phase).toBe('rejected')

    await intake.loadApproval('j1')
    await flushPromises()
    api.decideApproval.mockRejectedValueOnce(new IntakeApiError('forbidden', 403))
    await intake.decideApproval('j1', 'reject')
    await flushPromises()
    expect(intake.approvalByJob.value.j1?.submission?.phase).toBe('rejected')
    expect(sessionEpoch()).toBe(epoch)
  })

  it.each([
    ['网络失败', new IntakeApiError('network')],
    ['超时', new IntakeApiError('timeout')],
    ['5xx', new IntakeApiError('failed', 503)],
  ])('%s 保持结果不明，绝不自动重试', async (_label, error) => {
    const api = apiWithDefaults()
    api.fetchApproval.mockResolvedValue(approval({ version: 3, decision: null }))
    api.decideApproval.mockRejectedValue(error)
    const intake = await readyIntake(api)
    await intake.loadApproval('j1')
    await flushPromises()

    await intake.decideApproval('j1', 'approve')
    await flushPromises()

    expect(api.decideApproval).toHaveBeenCalledTimes(1)
    expect(intake.approvalByJob.value.j1?.submission?.phase).toBe('unknown')
  })

  it('提交在途时重复点击只发一个请求', async () => {
    const api = apiWithDefaults()
    api.fetchApproval.mockResolvedValue(approval({ version: 3, decision: null }))
    let resolve!: (value: ApprovalView) => void
    api.decideApproval.mockReturnValue(
      new Promise<ApprovalView>((done) => {
        resolve = done
      }),
    )
    const intake = await readyIntake(api)
    await intake.loadApproval('j1')
    await flushPromises()

    void intake.decideApproval('j1', 'approve')
    const second = await intake.decideApproval('j1', 'approve')
    expect(second.ok).toBe(false)
    expect(api.decideApproval).toHaveBeenCalledTimes(1)

    resolve(approval({ version: 4, decision: 'approve' }))
    await flushPromises()
    expect(intake.approvalByJob.value.j1?.submission?.phase).toBe('accepted')
  })

  it('读取只显示当前状态，不把之前暂不明的提交洗成成功', async () => {
    const api = apiWithDefaults()
    api.fetchApproval.mockResolvedValueOnce(approval({ version: 3, decision: null }))
    api.decideApproval.mockRejectedValueOnce(new IntakeApiError('network'))
    const intake = await readyIntake(api)
    await intake.loadApproval('j1')
    await flushPromises()
    await intake.decideApproval('j1', 'approve')
    await flushPromises()
    expect(intake.approvalByJob.value.j1?.submission?.phase).toBe('unknown')

    api.fetchApproval.mockResolvedValueOnce(approval({ version: 4, decision: 'approve' }))
    await intake.loadApproval('j1')
    await flushPromises()

    expect(intake.approvalByJob.value.j1?.view?.decision).toBe('approve')
    expect(intake.approvalByJob.value.j1?.submission?.phase).toBe('unknown')
    expect(intake.approvalByJob.value.j1?.submission?.reverified).toBe(true)
    expect(intake.approvalCandidateId.value).toBeNull()
  })

  it('暂不明后若重新读取仍未决定，只允许显式的新一次确认', async () => {
    const api = apiWithDefaults()
    api.fetchApproval.mockResolvedValue(approval({ version: 3, decision: null }))
    api.decideApproval
      .mockRejectedValueOnce(new IntakeApiError('timeout'))
      .mockResolvedValueOnce(approval({ version: 4, decision: 'reject' }))
    const intake = await readyIntake(api)
    await intake.loadApproval('j1')
    await flushPromises()
    await intake.decideApproval('j1', 'approve')
    await flushPromises()

    // 未重新读取前，即使视图仍未决定也不能再次提交。
    const beforeRead = await intake.decideApproval('j1', 'approve')
    expect(beforeRead.ok).toBe(false)
    expect(api.decideApproval).toHaveBeenCalledTimes(1)

    await intake.loadApproval('j1')
    await flushPromises()
    expect(intake.approvalCandidateId.value).toBe('j1')
    expect(intake.approvalByJob.value.j1?.submission?.phase).toBe('unknown')
    expect(intake.approvalByJob.value.j1?.submission?.reverified).toBe(true)
    // 前一次仍是 unknown；第二次必须由调用方显式发起。
    expect(api.decideApproval).toHaveBeenCalledTimes(1)

    const result = await intake.decideApproval('j1', 'reject')
    await flushPromises()
    expect(result.ok).toBe(true)
    expect(api.decideApproval).toHaveBeenCalledTimes(2)
    expect(intake.approvalByJob.value.j1?.submission?.phase).toBe('accepted')
  })
})

describe('useIntake 审批：乱序与会话结束', () => {
  it('切换任务后，晚到的旧响应不能写进新面板', async () => {
    const api = apiWithDefaults()
    let resolve1!: (value: ApprovalView) => void
    let resolve2!: (value: ApprovalView) => void
    api.fetchApproval.mockImplementation((id: string) => {
      return new Promise<ApprovalView>((done) => {
        if (id === 'j1') resolve1 = done
        else resolve2 = done
      })
    })
    const intake = await readyIntake(api)

    void intake.loadApproval('j1')
    void intake.loadApproval('j2')
    resolve1(approval({ job_id: 'j1', version: 9 }))
    await flushPromises()
    // j1 已被 j2 取代，不能保持假的载入中，也不能写回旧视图。
    expect(intake.approvalByJob.value.j1?.phase).toBe('idle')
    expect(intake.approvalByJob.value.j1?.view).toBeNull()

    resolve2(approval({ job_id: 'j2', version: 5 }))
    await flushPromises()
    expect(intake.approvalByJob.value.j2?.phase).toBe('ready')
    expect(intake.approvalByJob.value.j2?.view?.version).toBe(5)
  })

  it('会话结束（stop）后，晚到的审批响应不写入旧会话', async () => {
    const api = apiWithDefaults()
    let resolve!: (value: ApprovalView) => void
    api.fetchApproval.mockReturnValue(
      new Promise<ApprovalView>((done) => {
        resolve = done
      }),
    )
    const intake = await readyIntake(api)

    void intake.loadApproval('j1')
    intake.stop()
    resolve(approval({ version: 9 }))
    await flushPromises()

    expect(intake.approvalByJob.value.j1?.view).toBeNull()
  })
})

describe('useIntake 审批：POST 与 GET 相互独立（评审修正）', () => {
  function deferred<T>() {
    let resolve!: (value: T) => void
    let reject!: (error: unknown) => void
    const promise = new Promise<T>((done, fail) => {
      resolve = done
      reject = fail
    })
    return { promise, resolve, reject }
  }

  it('提交在途时同任务的显式读取不发请求，也不会把 sending 标成已重新读取', async () => {
    const api = apiWithDefaults()
    api.fetchApproval.mockResolvedValue(approval({ version: 3, decision: null }))
    const post = deferred<ApprovalView>()
    api.decideApproval.mockReturnValue(post.promise)
    const intake = await readyIntake(api)
    await intake.loadApproval('j1')
    await flushPromises()
    expect(api.fetchApproval).toHaveBeenCalledTimes(1)

    const submitting = intake.decideApproval('j1', 'approve', 3)
    await flushPromises()
    expect(intake.approvalByJob.value.j1?.submission?.phase).toBe('sending')

    await intake.loadApproval('j1')
    await flushPromises()
    expect(api.fetchApproval).toHaveBeenCalledTimes(1)
    expect(intake.approvalByJob.value.j1?.submission?.phase).toBe('sending')
    expect(intake.approvalByJob.value.j1?.submission?.reverified).toBe(false)

    // 在途期间的第二个命令被组合式函数独立拒绝，不依赖界面是否禁用按钮。
    const duplicate = await intake.decideApproval('j1', 'reject', 3)
    expect(duplicate.ok).toBe(false)
    expect(api.decideApproval).toHaveBeenCalledTimes(1)

    post.resolve(approval({ version: 4, decision: 'approve' }))
    await submitting
    await flushPromises()
    const submission = intake.approvalByJob.value.j1?.submission
    expect(submission?.phase).toBe('accepted')
    expect(submission?.acceptedVersion).toBe(4)
    expect(submission?.reverified).toBe(false)
    expect(api.decideApproval).toHaveBeenCalledTimes(1)
  })

  it('读取在途时不能开始提交；读取完成后才可由显式确认提交', async () => {
    const api = apiWithDefaults()
    const get = deferred<ApprovalView>()
    api.fetchApproval.mockReturnValue(get.promise)
    const intake = await readyIntake(api)

    void intake.loadApproval('j1')
    await flushPromises()
    const early = await intake.decideApproval('j1', 'approve', 0)
    expect(early.ok).toBe(false)
    expect(api.decideApproval).not.toHaveBeenCalled()

    get.resolve(approval({ version: 0, decision: null }))
    await flushPromises()
    expect(intake.approvalCandidateId.value).toBe('j1')
    expect(api.decideApproval).not.toHaveBeenCalled()
  })

  it('已接受回执不被更旧的读取回放覆盖，较新的读取才更新当前视图', async () => {
    const api = apiWithDefaults()
    api.fetchApproval.mockResolvedValueOnce(approval({ version: 3, decision: null }))
    api.decideApproval.mockResolvedValue(approval({ version: 4, decision: 'approve' }))
    const intake = await readyIntake(api)
    await intake.loadApproval('j1')
    await flushPromises()
    await intake.decideApproval('j1', 'approve', 3)
    await flushPromises()

    // 落后的副本返回比已接受结果更旧的版本：保留已接受历史。
    api.fetchApproval.mockResolvedValueOnce(approval({ version: 3, decision: null }))
    await intake.loadApproval('j1')
    await flushPromises()
    const stale = intake.approvalByJob.value.j1
    expect(stale?.phase).toBe('ready')
    expect(stale?.view?.version).toBe(4)
    expect(stale?.view?.decision).toBe('approve')
    expect(stale?.submission?.phase).toBe('accepted')
    expect(stale?.submission?.acceptedVersion).toBe(4)

    // 其他管理员之后改动：新读取更新当前视图，但已接受的操作结果保持不变。
    api.fetchApproval.mockResolvedValueOnce(approval({ version: 5, decision: 'reject' }))
    await intake.loadApproval('j1')
    await flushPromises()
    const current = intake.approvalByJob.value.j1
    expect(current?.view?.version).toBe(5)
    expect(current?.view?.decision).toBe('reject')
    expect(current?.submission?.acceptedVersion).toBe(4)
    expect(current?.submission?.decision).toBe('approve')
    expect(api.decideApproval).toHaveBeenCalledTimes(1)
  })

  it('拒绝决定的回执不声称创建了绑定任务', async () => {
    const api = apiWithDefaults()
    api.fetchApproval.mockResolvedValue(approval({ version: 0, decision: null }))
    api.decideApproval.mockResolvedValue(approval({ version: 1, decision: 'reject' }))
    const intake = await readyIntake(api)
    await intake.loadApproval('j1')
    await flushPromises()
    await intake.decideApproval('j1', 'reject', 0)
    await flushPromises()

    expect(intake.notice.value?.text).toContain('拒绝')
    expect(intake.notice.value?.text).not.toContain('创建本地模拟绑定任务')
  })
})
