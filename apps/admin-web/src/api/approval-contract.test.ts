import { describe, expect, it } from 'vitest'
import { sessionEpoch } from './session-guard'
import { decideApproval, fetchApproval, type ApprovalCommand } from './intake'

// 审批 DTO 与传输层约定：
// - 只用同源 cookie；请求不得出现 Authorization/Cookie 头。
// - job_id 必须与请求一致；版本是非负安全整数；服务端总会序列化 decision：
//   缺失即不可信，null 只与版本 0 配对，approve/reject 必须是版本 >= 1。
// - task/audit/binding_audit 有上限并逐项白名单化；未知字段不进入界面。

const RAW = {
  job_id: 'j1',
  version: 2,
  decision: 'approve',
  simulated: true,
  task: {
    approval_version: 1,
    status: 'succeeded',
    attempts: 1,
    reason: null,
    simulated: true,
    result: { secret: 'task-secret' },
  },
  audit: [
    {
      approval_version: 1,
      instance_id: 7,
      event: 'approve',
      details: {
        actor_id: 3,
        rule_version: 4,
        plan_version: 1,
        model: 'simulation/pass',
        simulated: true,
        credential: 'audit-secret',
      },
      raw_request: 'POST /secret',
    },
  ],
  binding_audit: [
    {
      binding_id: 'b1',
      operation_id: 'op1',
      state: 'succeeded',
      instance: 'demo-instance',
      group: 'g-plus',
      model: 'simulation/pass',
      approval_version: 1,
      rule_version: 4,
      plan_version: 1,
      simulated: true,
      details: { secret: 'binding-secret' },
    },
  ],
  server_request: 'raw-body-secret',
}

function fetchReturning(payload: unknown, calls: { url: string; init?: RequestInit }[] = []) {
  return (async (input: RequestInfo | URL, init?: RequestInit) => {
    calls.push({ url: String(input), init })
    return new Response(JSON.stringify(payload), { status: 200 })
  }) as typeof fetch
}

describe('审批 DTO：同源与白名单', () => {
  it('GET 使用同源凭据，只保留白名单字段', async () => {
    const calls: { url: string; init?: RequestInit }[] = []
    const view = await fetchApproval('j1', { fetchImpl: fetchReturning(RAW, calls) })

    expect(calls).toHaveLength(1)
    expect(calls[0]!.url).toBe('/api/v1/intake/jobs/j1/approval')
    expect(calls[0]!.init?.credentials).toBe('same-origin')
    const headers = (calls[0]!.init?.headers ?? {}) as Record<string, string>
    expect(Object.keys(headers).map((name) => name.toLowerCase())).not.toContain('authorization')
    expect(Object.keys(headers).map((name) => name.toLowerCase())).not.toContain('cookie')

    expect(view).toEqual({
      job_id: 'j1',
      version: 2,
      decision: 'approve',
      simulated: true,
      task: {
        approval_version: 1,
        status: 'succeeded',
        attempts: 1,
        reason: null,
        simulated: true,
      },
      audit: [
        {
          approval_version: 1,
          instance_id: 7,
          event: 'approve',
          details: {
            actor_id: 3,
            rule_version: 4,
            plan_version: 1,
            model: 'simulation/pass',
            simulated: true,
          },
        },
      ],
      binding_audit: [
        {
          binding_id: 'b1',
          operation_id: 'op1',
          state: 'succeeded',
          instance: 'demo-instance',
          group: 'g-plus',
          model: 'simulation/pass',
          approval_version: 1,
          rule_version: 4,
          plan_version: 1,
          simulated: true,
        },
      ],
    })
    const serialized = JSON.stringify(view)
    expect(serialized).not.toContain('secret')
    expect(serialized).not.toContain('credential')
    expect(serialized).not.toContain('raw_request')
  })

  it('POST 请求体只有 expected_version 与 decision', async () => {
    const calls: { url: string; init?: RequestInit }[] = []
    const command = {
      expected_version: 2,
      decision: 'approve',
      target: 'evil-instance',
      model: 'other/model',
    }
    await decideApproval('j1', command as unknown as ApprovalCommand, {
      fetchImpl: fetchReturning({ ...RAW, version: 3, decision: 'approve' }, calls),
    })

    expect(calls[0]!.init?.method).toBe('POST')
    expect(calls[0]!.init?.credentials).toBe('same-origin')
    expect(JSON.parse(String(calls[0]!.init?.body))).toEqual({
      expected_version: 2,
      decision: 'approve',
    })
  })
})

describe('审批 DTO：严格拒绝不一致或越界的响应', () => {
  it.each([
    ['job_id 不一致', { ...RAW, job_id: 'j2' }],
    ['版本为负', { ...RAW, version: -1 }],
    ['版本非整数', { ...RAW, version: 1.5 }],
    ['版本超出安全整数', { ...RAW, version: Number.MAX_SAFE_INTEGER + 1 }],
    ['未知决定', { ...RAW, decision: 'maybe' }],
    // 真实 DTO 形状：服务端 Option<String> 总是序列化 decision（null 或字符串），键缺失即畸形。
    [
      '缺少 decision 字段',
      (() => {
        const rest: Record<string, unknown> = { ...RAW }
        delete rest.decision
        return rest
      })(),
    ],
    ['decision 为 undefined 等价缺失', { ...RAW, decision: undefined }],
    ['decision 为空串', { ...RAW, decision: '' }],
    ['decision 为 null 但版本大于 0', { ...RAW, version: 2, decision: null }],
    ['decision 为 approve 但版本为 0', { ...RAW, version: 0, decision: 'approve' }],
    ['decision 为 reject 但版本为 0', { ...RAW, version: 0, decision: 'reject' }],
    ['simulated 非布尔', { ...RAW, simulated: 'true' }],
    ['task 状态不是稳定码', { ...RAW, task: { ...RAW.task, status: 'bad status!' } }],
    ['task 版本越界', { ...RAW, task: { ...RAW.task, approval_version: -1 } }],
    ['审计事件含控制字符', { ...RAW, audit: [{ ...RAW.audit[0], event: 'approve\n' }] }],
    ['审计条目超过上限', { ...RAW, audit: Array.from({ length: 101 }, () => RAW.audit[0]) }],
    ['绑定审计缺少稳定引用', { ...RAW, binding_audit: [{ ...RAW.binding_audit[0], binding_id: '' }] }],
    ['绑定审计版本不安全', { ...RAW, binding_audit: [{ ...RAW.binding_audit[0], rule_version: 1.2 }] }],
    ['audit 不是数组', { ...RAW, audit: { items: [] } }],
  ])('%s', async (_label, payload) => {
    await expect(
      fetchApproval('j1', { fetchImpl: fetchReturning(payload) }),
    ).rejects.toMatchObject({ name: 'IntakeApiError', kind: 'invalid_response' })
  })

  it('POST 响应与请求任务不一致时同样按不可解析处理', async () => {
    await expect(
      decideApproval(
        'j1',
        { expected_version: 2, decision: 'approve' },
        { fetchImpl: fetchReturning({ ...RAW, job_id: 'j2', version: 3, decision: 'approve' }) },
      ),
    ).rejects.toMatchObject({ name: 'IntakeApiError', kind: 'invalid_response' })
  })

  it('接受 null 决定、模拟任务与空审计', async () => {
    const view = await fetchApproval(
      'j1',
      {
        fetchImpl: fetchReturning({
          job_id: 'j1',
          version: 0,
          decision: null,
          simulated: true,
          task: null,
          audit: [],
          binding_audit: [],
        }),
      },
    )
    expect(view.decision).toBeNull()
    expect(view.task).toBeNull()
    expect(view.audit).toEqual([])
    expect(view.binding_audit).toEqual([])
  })
})

describe('审批传输：403 保留会话，401 结束会话', () => {
  function statusFetch(status: number) {
    return (async () =>
      new Response(JSON.stringify({ error: { code: 'x', message: 'm' } }), { status })) as typeof fetch
  }

  it('POST 403 是 forbidden 且不轮换会话代际', async () => {
    const before = sessionEpoch()
    await expect(
      decideApproval('j1', { expected_version: 0, decision: 'approve' }, { fetchImpl: statusFetch(403) }),
    ).rejects.toMatchObject({ kind: 'forbidden', status: 403 })
    expect(sessionEpoch()).toBe(before)
  })

  it('POST 409 是 conflict 且不轮换会话代际', async () => {
    const before = sessionEpoch()
    await expect(
      decideApproval('j1', { expected_version: 0, decision: 'approve' }, { fetchImpl: statusFetch(409) }),
    ).rejects.toMatchObject({ kind: 'conflict', status: 409 })
    expect(sessionEpoch()).toBe(before)
  })

  it('POST 401 仍然结束当前会话代际', async () => {
    const before = sessionEpoch()
    await expect(
      decideApproval('j1', { expected_version: 0, decision: 'approve' }, { fetchImpl: statusFetch(401) }),
    ).rejects.toMatchObject({ kind: 'unauthorized', status: 401 })
    expect(sessionEpoch()).not.toBe(before)
  })
})
