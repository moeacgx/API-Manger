import { describe, expect, it, vi } from 'vitest'
import {
  ACCESS_BASE,
  AccessApiError,
  fetchCredential,
  fetchSetup,
  isOutcomeUncertain,
  runSetupCommand,
  writeCredential,
  type CredentialReference,
} from './access'

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })
}

function recording(make: () => Response) {
  const calls: { input: string; init: RequestInit }[] = []
  const fetchImpl = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    calls.push({ input: String(input), init: init ?? {} })
    return make()
  }) as unknown as typeof fetch
  return { fetchImpl, calls }
}

const headerNames = (init: RequestInit) =>
  Object.keys((init.headers ?? {}) as Record<string, string>).map((name) => name.toLowerCase())
const bodyOf = (init: RequestInit) => JSON.parse(String(init.body))

const SNAPSHOT = {
  users: [{ id: 1, login: 'admin', role: 'administrator', enabled: true, version: 3 }],
  instances: [
    { id: 7, stable_key: 'instance-7', display_name: '同名实例', enabled: true, version: 1 },
    { id: 8, stable_key: null, display_name: '同名实例', enabled: true, version: 2 },
  ],
  targets: [{ id: 11, instance_id: 7, enabled: true, version: 1 }],
  grants: [{ user_id: 1, instance_id: 7, target_id: null, capability: 'read' }],
}

const REF: CredentialReference = {
  id: 5,
  purpose: 'model_test',
  scope: { instance_id: 7, upstream_target_id: 11 },
  version: 2,
}

describe('设置快照 GET /access/setup', () => {
  it('同源 cookie、不缓存、不带 Authorization；同名实例保留各自的 ID 与稳定键', async () => {
    const { fetchImpl, calls } = recording(() => json(SNAPSHOT))
    const snapshot = await fetchSetup({ fetchImpl })

    expect(calls[0]!.input).toBe(`${ACCESS_BASE}/setup`)
    expect(calls[0]!.init.credentials).toBe('same-origin')
    expect(calls[0]!.init.cache).toBe('no-store')
    expect(headerNames(calls[0]!.init)).not.toContain('authorization')
    expect(snapshot.instances.map((item) => [item.id, item.stable_key])).toEqual([
      [7, 'instance-7'],
      [8, null],
    ])
    expect(snapshot.instances[0]!.display_name).toBe(snapshot.instances[1]!.display_name)
  })

  it('字段缺失或类型不对：响应不符合约定，不当作空快照', async () => {
    const { fetchImpl } = recording(() => json({ ...SNAPSHOT, users: [{ id: 'x' }] }))
    await expect(fetchSetup({ fetchImpl })).rejects.toMatchObject({ kind: 'invalid_response' })
  })
})

describe('安装命令 POST /access/setup/commands', () => {
  it('首个实例：版本 0，只带 display_name；回执只取白名单字段', async () => {
    const { fetchImpl, calls } = recording(() =>
      json({
        status: 'succeeded',
        operation_id: 31,
        object_kind: 'instance',
        object_id: 7,
        version: 1,
        stable_key: 'instance-7',
        target_id: null,
        leaked: 'must-not-appear',
      }),
    )
    const receipt = await runSetupCommand(
      { command: 'create_instance', expected_version: 0, display_name: '首个实例' },
      { fetchImpl },
    )

    expect(calls[0]!.init.method).toBe('POST')
    expect(calls[0]!.input).toBe(`${ACCESS_BASE}/setup/commands`)
    expect(bodyOf(calls[0]!.init)).toEqual({
      command: 'create_instance',
      expected_version: 0,
      display_name: '首个实例',
    })
    expect(receipt).toEqual({
      operation_id: 31,
      object_kind: 'instance',
      object_id: 7,
      version: 1,
      stable_key: 'instance-7',
      target_id: null,
    })
    expect(JSON.stringify(receipt)).not.toContain('must-not-appear')
  })

  it('创建人员：密码只在本次请求体里，不进 URL，不带 Authorization', async () => {
    const { fetchImpl, calls } = recording(() =>
      json({ status: 'succeeded', operation_id: 2, object_kind: 'user', object_id: 3, version: 1 }),
    )
    await runSetupCommand(
      { command: 'create_user', expected_version: 0, login: 'ops', password: 'synthetic-input-12', role: 'reader' },
      { fetchImpl },
    )

    expect(calls[0]!.input).not.toContain('synthetic')
    expect(headerNames(calls[0]!.init)).not.toContain('authorization')
    expect(bodyOf(calls[0]!.init)).toEqual({
      command: 'create_user',
      expected_version: 0,
      login: 'ops',
      password: 'synthetic-input-12',
      role: 'reader',
    })
  })

  it('授权命令带被授权人员的版本；创建目标带实例版本；用途授权下游不带目标', async () => {
    const ok = () => json({ status: 'succeeded', operation_id: 9, object_kind: 'grant', object_id: 1, version: 4 })
    const { fetchImpl, calls } = recording(ok)
    await runSetupCommand(
      { command: 'instance_grant', expected_version: 3, user_id: 1, instance_id: 7, permission: 'configure', granted: true },
      { fetchImpl },
    )
    await runSetupCommand({ command: 'create_target', expected_version: 1, instance_id: 7 }, { fetchImpl })
    await runSetupCommand(
      { command: 'credential_grant', expected_version: 4, user_id: 1, instance_id: 7, target_id: 11, purpose: 'model_test', granted: true },
      { fetchImpl },
    )
    await runSetupCommand(
      { command: 'credential_grant', expected_version: 5, user_id: 1, instance_id: 7, target_id: null, purpose: 'downstream_admin', granted: false },
      { fetchImpl },
    )

    expect(bodyOf(calls[0]!.init)).toMatchObject({ command: 'instance_grant', expected_version: 3, permission: 'configure' })
    expect(bodyOf(calls[1]!.init)).toEqual({ command: 'create_target', expected_version: 1, instance_id: 7 })
    expect(bodyOf(calls[2]!.init)).toMatchObject({ target_id: 11, purpose: 'model_test' })
    expect(bodyOf(calls[3]!.init)).toMatchObject({ target_id: null, purpose: 'downstream_admin', granted: false })
  })

  it.each([
    [400, { status: 'invalid_request' }, 'invalid_request'],
    [401, { status: 'unauthenticated' }, 'unauthorized'],
    [403, { status: 'forbidden' }, 'forbidden'],
    [409, { status: 'stale_version' }, 'stale_version'],
    [409, { status: 'last_administrator' }, 'last_administrator'],
    [429, { status: 'try_later' }, 'rate_limited'],
    [503, { status: 'unavailable' }, 'unavailable'],
  ] as const)('HTTP %s %j 归为 %s', async (status, body, kind) => {
    const { fetchImpl } = recording(() => json(body, status))
    await expect(
      runSetupCommand({ command: 'create_instance', expected_version: 0, display_name: 'x' }, { fetchImpl }),
    ).rejects.toMatchObject({ kind, status })
  })

  it('错误对象与文案不回显响应正文或提交内容', async () => {
    const { fetchImpl } = recording(() => json({ status: 'forbidden', echo: 'synthetic-input-12', detail: 'db driver error' }, 403))
    try {
      await runSetupCommand(
        { command: 'reset_password', expected_version: 1, user_id: 1, password: 'synthetic-input-12' },
        { fetchImpl },
      )
      throw new Error('应当抛出错误')
    } catch (error) {
      expect(error).toBeInstanceOf(AccessApiError)
      expect(JSON.stringify(error)).not.toContain('synthetic-input-12')
      expect(String(error)).not.toContain('driver')
    }
  })

  it('网络失败与超时：结果不确定，不自动重发', async () => {
    const network = vi.fn(async () => {
      throw new TypeError('failed to fetch')
    }) as unknown as typeof fetch
    const error = await runSetupCommand({ command: 'create_target', expected_version: 1, instance_id: 7 }, { fetchImpl: network }).catch((e) => e)
    expect(error).toMatchObject({ kind: 'network' })
    expect(network).toHaveBeenCalledTimes(1)
    expect(isOutcomeUncertain(error)).toBe(true)
    expect(isOutcomeUncertain(new AccessApiError('forbidden'))).toBe(false)
    expect(isOutcomeUncertain(new AccessApiError('stale_version'))).toBe(false)
  })

  it('200 但回执缺字段：响应不符合约定，按结果不确定处理', async () => {
    const { fetchImpl } = recording(() => json({ status: 'succeeded', operation_id: 1 }))
    const error = await runSetupCommand({ command: 'create_target', expected_version: 1, instance_id: 7 }, { fetchImpl }).catch((e) => e)
    expect(error).toMatchObject({ kind: 'invalid_response' })
    expect(isOutcomeUncertain(error)).toBe(true)
  })
})

describe('凭据元数据与只写端点', () => {
  it('查询：downstream_admin 省略 target_id；上游用途带 target_id', async () => {
    const meta = { status: 'empty', reference: null, write_status: 'validator_unconfigured' }
    const { fetchImpl, calls } = recording(() => json(meta))
    await fetchCredential({ instance_id: 7, target_id: null, purpose: 'downstream_admin' }, { fetchImpl })
    await fetchCredential({ instance_id: 7, target_id: 11, purpose: 'model_test' }, { fetchImpl })

    expect(calls[0]!.input).toBe(`${ACCESS_BASE}/credentials?instance_id=7&purpose=downstream_admin`)
    expect(calls[1]!.input).toBe(`${ACCESS_BASE}/credentials?instance_id=7&target_id=11&purpose=model_test`)
  })

  it('撤销槽位的元数据保留墓碑引用与版本；响应里的多余字段被丢弃', async () => {
    const { fetchImpl } = recording(() =>
      json({ status: 'revoked', reference: REF, write_status: 'enabled', ciphertext: 'must-not-appear' }),
    )
    const meta = await fetchCredential({ instance_id: 7, target_id: 11, purpose: 'model_test' }, { fetchImpl })
    expect(meta).toEqual({ status: 'revoked', reference: REF, write_status: 'enabled' })
    expect(JSON.stringify(meta)).not.toContain('must-not-appear')
  })

  it('create：版本 0；下游用途 scope 不带 upstream_target_id', async () => {
    const { fetchImpl, calls } = recording(() => json({ status: 'succeeded', operation_id: 4, reference: REF }))
    await writeCredential(
      { command: 'create', scope: { instance_id: 7, upstream_target_id: 11 }, purpose: 'upstream_admin', expected_version: 0, candidate: 'synthetic-candidate' },
      { fetchImpl },
    )
    await writeCredential(
      { command: 'create', scope: { instance_id: 7, upstream_target_id: null }, purpose: 'downstream_admin', expected_version: 0, candidate: 'synthetic-candidate' },
      { fetchImpl },
    )

    expect(bodyOf(calls[0]!.init)).toEqual({
      command: 'create',
      scope: { instance_id: 7, upstream_target_id: 11 },
      purpose: 'upstream_admin',
      expected_version: 0,
      candidate: 'synthetic-candidate',
    })
    expect(bodyOf(calls[1]!.init).scope).toEqual({ instance_id: 7 })
    expect(calls[0]!.input).not.toContain('synthetic')
    expect(headerNames(calls[0]!.init)).not.toContain('authorization')
  })

  it('rotate 带引用与一致的版本；revoke 不带候选', async () => {
    const { fetchImpl, calls } = recording(() => json({ status: 'succeeded', operation_id: 6, reference: { ...REF, version: 3 } }))
    const receipt = await writeCredential({ command: 'rotate', reference: REF, expected_version: REF.version, candidate: 'synthetic-candidate' }, { fetchImpl })
    await writeCredential({ command: 'revoke', reference: REF, expected_version: REF.version }, { fetchImpl })

    expect(receipt.reference.version).toBe(3)
    expect(bodyOf(calls[0]!.init)).toMatchObject({ command: 'rotate', expected_version: 2, candidate: 'synthetic-candidate' })
    expect(bodyOf(calls[1]!.init)).toEqual({ command: 'revoke', reference: REF, expected_version: 2 })
    expect('candidate' in bodyOf(calls[1]!.init)).toBe(false)
  })

  it.each([
    [503, { status: 'unproven', operation_id: null }, 'unproven'],
    [422, { status: 'rejected', operation_id: 12 }, 'rejected'],
    [504, { status: 'timed_out', operation_id: null }, 'timed_out'],
    [409, { status: 'stale_version' }, 'stale_version'],
    [403, { status: 'forbidden' }, 'forbidden'],
    [401, { status: 'unauthenticated' }, 'unauthorized'],
  ] as const)('凭据写入 HTTP %s %j 归为 %s', async (status, body, kind) => {
    const { fetchImpl } = recording(() => json(body, status))
    const error = await writeCredential({ command: 'revoke', reference: REF, expected_version: 2 }, { fetchImpl }).catch((e) => e)
    expect(error).toMatchObject({ kind, status })
  })

  it('失败只暴露固定码与操作号，不含候选', async () => {
    const { fetchImpl } = recording(() => json({ status: 'rejected', operation_id: 12, echo: 'synthetic-candidate' }, 422))
    const error = await writeCredential({ command: 'rotate', reference: REF, expected_version: 2, candidate: 'synthetic-candidate' }, { fetchImpl }).catch((e) => e)
    expect(error.operationId).toBe(12)
    expect(JSON.stringify(error)).not.toContain('synthetic-candidate')
  })
})
