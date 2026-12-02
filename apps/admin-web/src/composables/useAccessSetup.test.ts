import { flushPromises } from '@vue/test-utils'
import { describe, expect, it, vi } from 'vitest'
import { AccessApiError, type AccessApi, type SetupCommand, type SetupReceipt, type SetupSnapshot } from '@/api/access'
import { useAccessSetup } from './useAccessSetup'

const SNAP: SetupSnapshot = {
  users: [{ id: 1, login: 'admin', role: 'administrator', enabled: true, version: 3 }],
  instances: [{ id: 7, stable_key: 'instance-7', display_name: '实例', enabled: true, version: 1 }],
  targets: [],
  grants: [],
}
const RECEIPT: SetupReceipt = {
  operation_id: 1,
  object_kind: 'target',
  object_id: 11,
  version: 1,
  stable_key: null,
  target_id: 11,
}
const COMMAND: SetupCommand = { command: 'create_target', expected_version: 1, instance_id: 7 }

function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((r) => {
    resolve = r
  })
  return { promise, resolve }
}

function makeApi() {
  return {
    fetchSetup: vi.fn<AccessApi['fetchSetup']>(async () => SNAP),
    runSetupCommand: vi.fn<AccessApi['runSetupCommand']>(async () => RECEIPT),
    fetchCredential: vi.fn<AccessApi['fetchCredential']>(),
    writeCredential: vi.fn<AccessApi['writeCredential']>(),
  }
}

async function start(api = makeApi()) {
  const setup = useAccessSetup({ api: api as unknown as AccessApi })
  await flushPromises()
  return { api, setup }
}

describe('useAccessSetup：读取', () => {
  it('创建后读取快照；autoLoad 关闭时保持 idle 且不发请求', async () => {
    const { api, setup } = await start()
    expect(setup.phase.value).toBe('ready')
    expect(setup.snapshot.value).toEqual(SNAP)
    expect(api.fetchSetup).toHaveBeenCalledTimes(1)

    const idle = makeApi()
    const off = useAccessSetup({ api: idle as unknown as AccessApi, autoLoad: false })
    expect(off.phase.value).toBe('idle')
    expect(idle.fetchSetup).not.toHaveBeenCalled()
    setup.stop()
    off.stop()
  })

  it('403：不再展示旧快照；其他失败保留旧快照供核对', async () => {
    const { api, setup } = await start()
    api.fetchSetup.mockRejectedValueOnce(new AccessApiError('unavailable', 503))
    await setup.load()
    expect(setup.phase.value).toBe('error')
    expect(setup.snapshot.value).toEqual(SNAP)

    api.fetchSetup.mockRejectedValueOnce(new AccessApiError('forbidden', 403))
    await setup.load()
    expect(setup.snapshot.value).toBeNull()
    setup.stop()
  })
})

describe('useAccessSetup：命令', () => {
  it('成功后以服务端快照为准重新读取', async () => {
    const { api, setup } = await start()
    const outcome = await setup.run(COMMAND)

    expect(outcome).toEqual({ ok: true, receipt: RECEIPT })
    expect(api.runSetupCommand).toHaveBeenCalledTimes(1)
    expect(api.runSetupCommand.mock.calls[0]![0]).toEqual(COMMAND)
    expect(api.fetchSetup).toHaveBeenCalledTimes(2)
    setup.stop()
  })

  it('409：进入待重新读取，不自动重试；显式重新读取后才能再提交', async () => {
    const { api, setup } = await start()
    api.runSetupCommand.mockRejectedValueOnce(new AccessApiError('stale_version', 409))

    const first = await setup.run(COMMAND)
    expect(first).toMatchObject({ ok: false, uncertain: false })
    expect(setup.recheck.value).toBe('stale_version')
    expect(api.runSetupCommand).toHaveBeenCalledTimes(1)
    expect(api.fetchSetup).toHaveBeenCalledTimes(1)

    const blocked = await setup.run(COMMAND)
    expect(blocked.ok).toBe(false)
    expect(api.runSetupCommand).toHaveBeenCalledTimes(1)

    await setup.load()
    expect(setup.recheck.value).toBeNull()
    expect(setup.failure.value).toBeNull()
    await setup.run(COMMAND)
    expect(api.runSetupCommand).toHaveBeenCalledTimes(2)
    setup.stop()
  })

  it('网络失败：结果不确定，只发一次，必须先重新读取', async () => {
    const { api, setup } = await start()
    api.runSetupCommand.mockRejectedValueOnce(new AccessApiError('network'))

    const outcome = await setup.run(COMMAND)
    expect(outcome).toMatchObject({ ok: false, uncertain: true })
    expect(setup.recheck.value).toBe('uncertain')
    await setup.run(COMMAND)
    expect(api.runSetupCommand).toHaveBeenCalledTimes(1)
    setup.stop()
  })

  it('最后管理员保护：失败原因保留，不要求重新读取也不标为不确定', async () => {
    const { api, setup } = await start()
    api.runSetupCommand.mockRejectedValueOnce(new AccessApiError('last_administrator', 409))

    const outcome = await setup.run(COMMAND)
    expect(outcome).toMatchObject({ ok: false, uncertain: false })
    expect((setup.failure.value as AccessApiError).kind).toBe('last_administrator')
    expect(setup.recheck.value).toBeNull()
    setup.stop()
  })

  it('重复提交：处理中的第二次激活不发请求', async () => {
    const { api, setup } = await start()
    const pending = deferred<SetupReceipt>()
    api.runSetupCommand.mockReturnValueOnce(pending.promise)

    const first = setup.run(COMMAND)
    const second = await setup.run(COMMAND)
    expect(second.ok).toBe(false)
    pending.resolve(RECEIPT)
    await first
    expect(api.runSetupCommand).toHaveBeenCalledTimes(1)
    setup.stop()
  })

  it('会话结束（stop）后：迟到的回执不触发读取，也不再发新命令', async () => {
    const { api, setup } = await start()
    const pending = deferred<SetupReceipt>()
    api.runSetupCommand.mockReturnValueOnce(pending.promise)

    const running = setup.run(COMMAND)
    setup.stop()
    pending.resolve(RECEIPT)
    expect((await running).ok).toBe(false)
    expect(api.fetchSetup).toHaveBeenCalledTimes(1)
    expect((await setup.run(COMMAND)).ok).toBe(false)
    expect(api.runSetupCommand).toHaveBeenCalledTimes(1)
  })

  it('读取的旧响应被新读取取代，迟到的旧快照不覆盖当前页', async () => {
    const { api, setup } = await start()
    const old = deferred<SetupSnapshot>()
    api.fetchSetup.mockReturnValueOnce(old.promise)
    const stale = setup.load()
    api.fetchSetup.mockResolvedValueOnce({ ...SNAP, instances: [] })
    await setup.load()
    old.resolve(SNAP)
    await stale
    expect(setup.snapshot.value?.instances).toEqual([])
    setup.stop()
  })
})

describe('useAccessSetup：读取失败时的写入门禁与安全回执', () => {
  it('暂时性读取失败保留旧快照供核对，但不再是 ready：组合式入口拒绝提交', async () => {
    const { api, setup } = await start()
    api.fetchSetup.mockRejectedValueOnce(new AccessApiError('unavailable', 503))

    await setup.load()
    expect(setup.phase.value).toBe('error')
    expect(setup.snapshot.value).toEqual(SNAP)

    const blocked = await setup.run(COMMAND)
    expect(blocked.ok).toBe(false)
    expect(api.runSetupCommand).not.toHaveBeenCalled()

    api.fetchSetup.mockResolvedValueOnce(SNAP)
    await setup.load()
    expect((await setup.run(COMMAND)).ok).toBe(true)
    expect(api.runSetupCommand).toHaveBeenCalledTimes(1)
    setup.stop()
  })

  it('成功后刷新 503：保留已投影的安全回执与“列表未更新”，只重读不重发', async () => {
    const { api, setup } = await start()
    api.fetchSetup.mockRejectedValueOnce(new AccessApiError('unavailable', 503))

    const outcome = await setup.run(COMMAND)
    expect(outcome).toEqual({ ok: true, receipt: RECEIPT })
    expect(setup.phase.value).toBe('error')
    expect(setup.receipt.value).toEqual(RECEIPT)
    expect(api.runSetupCommand).toHaveBeenCalledTimes(1)

    // 刷新失败后不能继续提交新命令；恢复只有重读。
    expect((await setup.run(COMMAND)).ok).toBe(false)
    expect(api.runSetupCommand).toHaveBeenCalledTimes(1)
    await setup.load()
    expect(setup.phase.value).toBe('ready')
    expect(setup.receipt.value).toBeNull()
  })

  it('只收到不确定的传输结果时不标成功，也不产生回执', async () => {
    const { api, setup } = await start()
    api.runSetupCommand.mockRejectedValueOnce(new AccessApiError('network'))

    const outcome = await setup.run(COMMAND)
    expect(outcome).toMatchObject({ ok: false, uncertain: true })
    expect(setup.receipt.value).toBeNull()
    setup.stop()
  })

  it('失去读取许可（403）与会话结束：不保留旧回执', async () => {
    const { api, setup } = await start()
    api.fetchSetup.mockRejectedValueOnce(new AccessApiError('unavailable', 503))
    await setup.run(COMMAND)
    expect(setup.receipt.value).not.toBeNull()

    api.fetchSetup.mockRejectedValueOnce(new AccessApiError('forbidden', 403))
    await setup.load()
    expect(setup.receipt.value).toBeNull()
    expect(setup.snapshot.value).toBeNull()

    // 403 之后不再是 ready：即使再次写入也不会发请求，更不会产生回执。
    expect((await setup.run(COMMAND)).ok).toBe(false)
    expect(setup.receipt.value).toBeNull()

    // 重新读回 ready 后的一次成功写入（刷新失败）才产生回执；会话结束随即清空。
    api.fetchSetup.mockResolvedValueOnce(SNAP)
    await setup.load()
    api.fetchSetup.mockRejectedValueOnce(new AccessApiError('unavailable', 503))
    await setup.run(COMMAND)
    expect(setup.receipt.value).not.toBeNull()
    setup.stop()
    expect(setup.receipt.value).toBeNull()
  })

  it('clearReceipt 只清回执，不影响快照', async () => {
    const { api, setup } = await start()
    api.fetchSetup.mockRejectedValueOnce(new AccessApiError('unavailable', 503))
    await setup.run(COMMAND)
    expect(setup.receipt.value).not.toBeNull()

    setup.clearReceipt()
    expect(setup.receipt.value).toBeNull()
    expect(setup.snapshot.value).toEqual(SNAP)
    setup.stop()
  })
})
