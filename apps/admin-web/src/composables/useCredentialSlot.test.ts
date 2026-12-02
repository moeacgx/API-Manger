import { flushPromises } from '@vue/test-utils'
import { describe, expect, it, vi } from 'vitest'
import {
  AccessApiError,
  type AccessApi,
  type CredentialMeta,
  type CredentialReceipt,
  type CredentialReference,
} from '@/api/access'
import { useCredentialSlot } from './useCredentialSlot'

const REF: CredentialReference = {
  id: 5,
  purpose: 'model_test',
  scope: { instance_id: 7, upstream_target_id: 11 },
  version: 2,
}
const UP = { instance_id: 7, target_id: 11, purpose: 'model_test' as const }
const meta = (status: CredentialMeta['status'], write: CredentialMeta['write_status']): CredentialMeta => ({
  status,
  reference: status === 'empty' ? null : REF,
  write_status: write,
})
const RECEIPT: CredentialReceipt = { operation_id: 4, reference: { ...REF, version: 3 } }
const SECRET = 'synthetic-candidate-value'

function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((r) => {
    resolve = r
  })
  return { promise, resolve }
}

function setup(initial: CredentialMeta) {
  const api = {
    fetchSetup: vi.fn<AccessApi['fetchSetup']>(),
    runSetupCommand: vi.fn<AccessApi['runSetupCommand']>(),
    fetchCredential: vi.fn<AccessApi['fetchCredential']>(async () => initial),
    writeCredential: vi.fn<AccessApi['writeCredential']>(async () => RECEIPT),
  }
  const slot = useCredentialSlot({ api: api as unknown as AccessApi })
  return { api, slot }
}

async function opened(initial: CredentialMeta) {
  const made = setup(initial)
  await made.slot.open(UP)
  await flushPromises()
  return made
}

describe('useCredentialSlot：选择与状态', () => {
  it('上游用途必须带目标，downstream_admin 不带：选择不合法时不发请求', async () => {
    const { api, slot } = setup(meta('empty', 'enabled'))
    await slot.open({ instance_id: 7, target_id: null, purpose: 'upstream_admin' })
    expect((slot.error.value as AccessApiError).kind).toBe('invalid_request')
    await slot.open({ instance_id: 7, target_id: 11, purpose: 'downstream_admin' })
    expect(slot.phase.value).toBe('error')
    expect(api.fetchCredential).not.toHaveBeenCalled()

    await slot.open({ instance_id: 7, target_id: null, purpose: 'downstream_admin' })
    expect(api.fetchCredential).toHaveBeenCalledTimes(1)
    slot.stop()
  })

  it('验证器未启用：不能录入或轮换；已有引用仍能撤销', async () => {
    const empty = await opened(meta('empty', 'validator_unconfigured'))
    expect(empty.slot.actions.value).toEqual({ create: false, rotate: false, revoke: false })
    const present = await opened(meta('present', 'validator_unconfigured'))
    expect(present.slot.actions.value).toEqual({ create: false, rotate: false, revoke: true })
    expect((await present.slot.rotate(SECRET)).ok).toBe(false)
    expect(present.api.writeCredential).not.toHaveBeenCalled()
    empty.slot.stop()
    present.slot.stop()
  })

  it('三种状态各自的可用动作：待配置只能录入，已存在可轮换与撤销，已撤销只能用当前引用轮换', async () => {
    const empty = await opened(meta('empty', 'enabled'))
    expect(empty.slot.actions.value).toEqual({ create: true, rotate: false, revoke: false })
    const present = await opened(meta('present', 'enabled'))
    expect(present.slot.actions.value).toEqual({ create: false, rotate: true, revoke: true })
    const revoked = await opened(meta('revoked', 'enabled'))
    expect(revoked.slot.actions.value).toEqual({ create: false, rotate: true, revoke: false })

    await revoked.slot.rotate(SECRET)
    expect(revoked.api.writeCredential.mock.calls[0]![0]).toEqual({
      command: 'rotate',
      reference: REF,
      expected_version: 2,
      candidate: SECRET,
    })
    empty.slot.stop()
    present.slot.stop()
    revoked.slot.stop()
  })

  it('create 用版本 0 与所选范围；成功后重新读取元数据', async () => {
    const { api, slot } = await opened(meta('empty', 'enabled'))
    expect((await slot.create(SECRET)).ok).toBe(true)
    expect(api.writeCredential.mock.calls[0]![0]).toEqual({
      command: 'create',
      scope: { instance_id: 7, upstream_target_id: 11 },
      purpose: 'model_test',
      expected_version: 0,
      candidate: SECRET,
    })
    expect(api.fetchCredential).toHaveBeenCalledTimes(2)
    slot.stop()
  })
})

describe('useCredentialSlot：失败与迟到响应', () => {
  it('轮换失败：现有引用与元数据保持不变，必须重新读取后才能再写；候选不留在状态里', async () => {
    const { api, slot } = await opened(meta('present', 'enabled'))
    api.writeCredential.mockRejectedValueOnce(new AccessApiError('rejected', 422, 12))

    const outcome = await slot.rotate(SECRET)
    expect(outcome.ok).toBe(false)
    expect(slot.meta.value).toEqual(meta('present', 'enabled'))
    expect(slot.recheck.value).toBe('failed')
    expect((await slot.rotate(SECRET)).ok).toBe(false)
    expect(api.writeCredential).toHaveBeenCalledTimes(1)
    expect(JSON.stringify([slot.failure.value, slot.meta.value, slot.query.value])).not.toContain(SECRET)

    await slot.reload()
    expect(slot.recheck.value).toBeNull()
    await slot.rotate(SECRET)
    expect(api.writeCredential).toHaveBeenCalledTimes(2)
    slot.stop()
  })

  it('409：要求重新读取；超时与网络失败：标为结果不确定，都不自动重发', async () => {
    const { api, slot } = await opened(meta('present', 'enabled'))
    api.writeCredential.mockRejectedValueOnce(new AccessApiError('stale_version', 409))
    await slot.revoke()
    expect(slot.recheck.value).toBe('stale_version')
    await slot.reload()
    api.writeCredential.mockRejectedValueOnce(new AccessApiError('timed_out', 504))
    await slot.revoke()
    expect(slot.recheck.value).toBe('uncertain')
    expect(api.writeCredential).toHaveBeenCalledTimes(2)
    slot.stop()
  })

  it('撤销：用当前引用与一致的版本，不带候选', async () => {
    const { api, slot } = await opened(meta('present', 'enabled'))
    await slot.revoke()
    expect(api.writeCredential.mock.calls[0]![0]).toEqual({ command: 'revoke', reference: REF, expected_version: 2 })
    slot.stop()
  })

  it('重复提交：写入处理中不发第二个请求', async () => {
    const { api, slot } = await opened(meta('present', 'enabled'))
    const pending = deferred<CredentialReceipt>()
    api.writeCredential.mockReturnValueOnce(pending.promise)
    const first = slot.rotate(SECRET)
    expect((await slot.rotate(SECRET)).ok).toBe(false)
    pending.resolve(RECEIPT)
    await first
    expect(api.writeCredential).toHaveBeenCalledTimes(1)
    slot.stop()
  })

  it('切换选择后：旧槽位迟到的读取与写入响应不覆盖当前选择', async () => {
    const { api, slot } = await opened(meta('present', 'enabled'))
    const pendingWrite = deferred<CredentialReceipt>()
    api.writeCredential.mockReturnValueOnce(pendingWrite.promise)
    const writing = slot.rotate(SECRET)

    const oldRead = deferred<CredentialMeta>()
    api.fetchCredential.mockReturnValueOnce(oldRead.promise)
    const switching = slot.open({ instance_id: 8, target_id: 12, purpose: 'upstream_admin' })
    api.fetchCredential.mockResolvedValueOnce(meta('empty', 'validator_unconfigured'))
    await slot.open({ instance_id: 9, target_id: null, purpose: 'downstream_admin' })

    oldRead.resolve(meta('revoked', 'enabled'))
    pendingWrite.resolve(RECEIPT)
    await Promise.all([writing, switching])
    await flushPromises()

    expect(slot.query.value).toEqual({ instance_id: 9, target_id: null, purpose: 'downstream_admin' })
    expect(slot.meta.value).toEqual(meta('empty', 'validator_unconfigured'))
    expect(slot.busy.value).toBe(false)
    slot.stop()
  })

  it('关闭后读不到旧槽位：stop 之后不再发起读取或写入', async () => {
    const { api, slot } = await opened(meta('present', 'enabled'))
    slot.stop()
    await slot.reload()
    expect((await slot.revoke()).ok).toBe(false)
    expect(api.fetchCredential).toHaveBeenCalledTimes(1)
    expect(api.writeCredential).not.toHaveBeenCalled()
  })
})
