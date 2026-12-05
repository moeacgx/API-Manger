import { describe, expect, it } from 'vitest'
import {
  OpsAgentApiError,
  parseCandidates,
  parseRun,
  parseRuns,
  parseSetting,
  parseSettings,
  parseWriteRun,
  parseWriteSetting,
} from './ops-agent-contract'
import {
  CREATED,
  EXPIRES,
  awaitingRunWire,
  job,
  jobWire,
  previewedRunWire,
  queuedRunWire,
  rejectedRunWire,
  settingWire,
} from './ops-agent-test-fixtures'

// 严格解码：未知字段、越界值、错误阶段/版本/目标整体拒绝；不做部分渲染。

function rejects(parse: () => unknown) {
  expect(parse).toThrowError(OpsAgentApiError)
  try {
    parse()
  } catch (error) {
    expect((error as OpsAgentApiError).kind).toBe('invalid_response')
  }
}

describe('任务引用', () => {
  it('解析固定字段并把 simulated 绑定为 true', () => {
    const value = job()
    expect(value).toMatchObject({
      jobId: 'job-1',
      ruleId: 'rule-18',
      ruleVersion: 3,
      planVersion: 2,
      instanceId: 1,
      modelKey: 'gpt-5.2-sol',
      targetGroup: '优享 Pro',
      confirmedTags: ['codex'],
      simulated: true,
    })
  })

  it('拒绝未知字段、非 true 的 simulated、错误类型与重复标签', () => {
    rejects(() => parseCandidates({ items: [{ ...jobWire(), extra: 1 }], truncated: false }))
    rejects(() => parseCandidates({ items: [jobWire({ simulated: false })], truncated: false }))
    rejects(() => parseCandidates({ items: [jobWire({ instance_id: '1' })], truncated: false }))
    rejects(() => parseCandidates({ items: [jobWire({ confirmed_tags: ['a', 'a'] })], truncated: false }))
    rejects(() => parseCandidates({ items: [jobWire({ rule_version: 0 })], truncated: false }))
  })

  it('接受目录模型键中的斜杠和服务端允许的键长度，拒绝空白', () => {
    const model_key = 'simulation/pass'
    const line_id = 'a'.repeat(200)
    expect(job({ model_key, line_id })).toMatchObject({ modelKey: model_key, lineId: line_id })
    rejects(() => job({ model_key: 'simulation/pass ' }))
    rejects(() => job({ line_id: 'a'.repeat(201) }))
    expect(job({ target_group: '优享 Pro' }).targetGroup).toBe('优享 Pro')
    rejects(() => job({ target_group: ' ' }))
    rejects(() => job({ target_group: '线'.repeat(86) }))
  })

  it('候选最多 20 条且 job_id 唯一', () => {
    const items = Array.from({ length: 20 }, (_, index) => jobWire({ job_id: `job-${index}` }))
    expect(parseCandidates({ items, truncated: true }).items).toHaveLength(20)
    rejects(() => parseCandidates({ items: [...items, jobWire({ job_id: 'job-extra' })], truncated: false }))
    rejects(() => parseCandidates({ items: [jobWire(), jobWire()], truncated: false }))
  })
})

describe('运行记录', () => {
  it('按阶段约束审批版本与模拟绑定状态', () => {
    expect(parseRun(previewedRunWire()).status).toBe('previewed')
    expect(parseRun(awaitingRunWire()).status).toBe('awaiting_approval')
    const queued = parseRun(queuedRunWire())
    expect(queued.bindingStatus).toBe('queued')
    expect(queued.approvalVersion).toBe(7)
    expect(parseRun(rejectedRunWire({ approval_version: null }))).toMatchObject({
      status: 'rejected', approvalVersion: null, bindingStatus: null,
    })
  })

  it('拒绝预览阶段带审批版本、带绑定、未知枚举与越界', () => {
    rejects(() => parseRun(previewedRunWire({ approval_version: 7 })))
    rejects(() => parseRun(previewedRunWire({ binding_status: 'queued' })))
    rejects(() => parseRun(queuedRunWire({ approval_version: null })))
    rejects(() => parseRun(rejectedRunWire({ approval_version: 1 })))
    rejects(() => parseRun(rejectedRunWire({ approval_version: null, binding_status: 'queued' })))
    rejects(() => parseRun(queuedRunWire({ status: 'done' })))
    rejects(() => parseRun(queuedRunWire({ binding_status: 'allocated' })))
    rejects(() => parseRun(queuedRunWire({ revision: 0 })))
    rejects(() => parseRun(queuedRunWire({ expires_at: CREATED })))
    rejects(() => parseRun(queuedRunWire({ created_at: '2026-12-06 01:00:00' })))
    rejects(() => parseRun({ ...queuedRunWire(), extra: true }))
    rejects(() => parseRun(queuedRunWire({ events: [{ kind: 'deployed', at: CREATED }] })))
  })

  it('历史按 (created_at,id) 倒序且 id 唯一', () => {
    const newer = queuedRunWire({
      id: 'run-2',
      created_at: '2026-12-06T02:00:00Z',
      expires_at: '2026-12-06T02:15:00Z',
      events: [
        { kind: 'matched', at: '2026-12-06T02:00:00Z' },
        { kind: 'submitted', at: '2026-12-06T02:00:00Z' },
        { kind: 'approved', at: '2026-12-06T02:00:00Z' },
      ],
    })
    const page = parseRuns({ items: [newer, queuedRunWire()], truncated: false })
    expect(page.items.map((item) => item.id)).toEqual(['run-2', 'run-1'])
    rejects(() => parseRuns({ items: [queuedRunWire(), newer], truncated: false }))
    rejects(() => parseRuns({ items: [queuedRunWire(), queuedRunWire()], truncated: false }))
    rejects(() =>
      parseRuns({
        items: Array.from({ length: 31 }, (_, index) => queuedRunWire({ id: `run-${31 - index}` })),
        truncated: false,
      }),
    )
  })
})

describe('设置', () => {
  it('默认关闭、15 分钟、版本从 0 起', () => {
    const value = parseSetting(settingWire())
    expect(value).toMatchObject({
      instanceId: '1',
      enabled: false,
      previewTtlMinutes: 15,
      revision: 0,
      canManage: true,
    })
  })

  it('只接受 15/30/60 与合法实例标识；列表实例唯一', () => {
    expect(parseSetting(settingWire({ preview_ttl_minutes: 60 })).previewTtlMinutes).toBe(60)
    rejects(() => parseSetting(settingWire({ preview_ttl_minutes: 20 })))
    rejects(() => parseSetting(settingWire({ instance_id: 0 })))
    rejects(() => parseSetting(settingWire({ instance_id: '01' })))
    rejects(() => parseSetting(settingWire({ revision: -1 })))
    rejects(() => parseSettings({ items: [settingWire(), settingWire()], truncated: false }))
  })
})

describe('写响应绑定目标、阶段与版本', () => {
  it('预览必须返回同一任务与 previewed 阶段', () => {
    expect(parseWriteRun(previewedRunWire(), { kind: 'preview', job: job() }).status).toBe('previewed')
    rejects(() =>
      parseWriteRun(previewedRunWire({ job: jobWire({ job_id: 'job-other' }) }), {
        kind: 'preview',
        job: job(),
      }),
    )
    rejects(() => parseWriteRun(awaitingRunWire(), { kind: 'preview', job: job() }))
  })

  it('transition 必须 revision+1 且阶段与动作一致', () => {
    expect(
      parseWriteRun(awaitingRunWire(), {
        kind: 'transition',
        action: 'submit',
        runId: 'run-1',
        expectedRevision: 1,
      }).status,
    ).toBe('awaiting_approval')
    expect(
      parseWriteRun(queuedRunWire(), {
        kind: 'transition',
        action: 'approve',
        runId: 'run-1',
        expectedRevision: 2,
      }).status,
    ).toBe('queued')
    expect(
      parseWriteRun(rejectedRunWire({ approval_version: null }), {
        kind: 'transition',
        action: 'reject',
        runId: 'run-1',
        expectedRevision: 2,
      }).status,
    ).toBe('rejected')

    rejects(() =>
      parseWriteRun(awaitingRunWire({ revision: 1 }), {
        kind: 'transition',
        action: 'submit',
        runId: 'run-1',
        expectedRevision: 1,
      }),
    )
    rejects(() =>
      parseWriteRun(queuedRunWire(), {
        kind: 'transition',
        action: 'reject',
        runId: 'run-1',
        expectedRevision: 2,
      }),
    )
    rejects(() =>
      parseWriteRun(queuedRunWire(), {
        kind: 'transition',
        action: 'approve',
        runId: 'run-other',
        expectedRevision: 2,
      }),
    )
  })

  it('设置写响应回显同值并要求 revision+1', () => {
    expect(
      parseWriteSetting(settingWire({ enabled: true, preview_ttl_minutes: 30, revision: 1 }), {
        instanceId: '1',
        enabled: true,
        previewTtlMinutes: 30,
        expectedRevision: 0,
      }).revision,
    ).toBe(1)
    rejects(() =>
      parseWriteSetting(settingWire({ enabled: true, preview_ttl_minutes: 30, revision: 2 }), {
        instanceId: '1',
        enabled: true,
        previewTtlMinutes: 30,
        expectedRevision: 0,
      }),
    )
    rejects(() =>
      parseWriteSetting(settingWire({ enabled: false, preview_ttl_minutes: 30, revision: 1 }), {
        instanceId: '1',
        enabled: true,
        previewTtlMinutes: 30,
        expectedRevision: 0,
      }),
    )
  })
})

describe('时间与边界', () => {
  it('接受带偏移的 RFC 3339，拒绝无效时间与早于创建的到期时间', () => {
    expect(parseRun(queuedRunWire({ created_at: '2026-12-06T09:00:00+08:00' })).createdAt).toBe(
      '2026-12-06T09:00:00+08:00',
    )
    rejects(() => parseRun(queuedRunWire({ created_at: '2026-13-06T01:00:00Z' })))
    rejects(() => parseRun(queuedRunWire({ expires_at: '2026-12-06T00:59:59Z' })))
    expect(EXPIRES).not.toBe(CREATED)
  })
})
