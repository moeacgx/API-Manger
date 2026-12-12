// 只测纯合同逻辑：全部为合成值，不启动浏览器、数据库、服务或网络。
import test from 'node:test'
import assert from 'node:assert/strict'
import { readEnv, wrongCandidate, parseProof, resolveScope, cookieOk, validMeta, validReceipt, validRefusal, validReference, newOps, proofUnchanged, auditMatches, slotOf } from './m2-credential-path.mjs'

const hex = (c) => c.repeat(64)
const goodEnv = { GITHUB_ACTIONS: 'true', M2_ISOLATED_FIXTURE: '1', M2_FIXTURE_PASSWORD: 'synthetic-value', M2_CREDENTIAL_CANDIDATE_V1: hex('a'), M2_CREDENTIAL_CANDIDATE_V2: hex('b') }
const setup = () => ({
  users: [{ id: 1, login: 'm2_admin' }],
  instances: [{ id: 10, display_name: '隔离凭据实例', stable_key: 'k1', enabled: true }, { id: 11, display_name: '隔离凭据旁路实例', stable_key: null, enabled: true }],
  targets: [{ id: 20, instance_id: 10, enabled: true }, { id: 21, instance_id: 11, enabled: true }],
})
const slot = { id: 5, instance_id: 10, target_id: 20, purpose: 'model_test', version: 1, row_write_marker: '123' }
const op = { id: 1, actor_id: 1, credential_id: 5, instance_id: 10, target_id: 20, purpose: 'model_test', expected_version: 0, committed_version: 1, result: 'succeeded' }
const ref = (version) => ({ id: 5, purpose: 'model_test', scope: { instance_id: 10, upstream_target_id: 20 }, version })

test('环境门禁精确', () => {
  assert.ok(readEnv(goodEnv))
  assert.equal(readEnv({ ...goodEnv, GITHUB_ACTIONS: 'false' }), null)
  assert.equal(readEnv({ ...goodEnv, M2_ISOLATED_FIXTURE: '0' }), null)
  assert.equal(readEnv({ ...goodEnv, M2_CREDENTIAL_CANDIDATE_V2: hex('a') }), null)
  assert.equal(readEnv({ ...goodEnv, M2_CREDENTIAL_CANDIDATE_V1: 'A'.repeat(64) }), null)
  assert.equal(readEnv({ ...goodEnv, M2_CREDENTIAL_CANDIDATE_V1: 'a'.repeat(63) }), null)
  assert.equal(readEnv({ ...goodEnv, M2_FIXTURE_PASSWORD: '' }), null)
  assert.equal(readEnv({ ...goodEnv, M2_FIXTURE_PASSWORD: undefined }), null)
})

test('错误候选独立随机且不同于合法候选', () => {
  const a = wrongCandidate([hex('a'), hex('b')])
  const b = wrongCandidate([hex('a'), hex('b')])
  assert.match(a, /^[0-9a-f]{64}$/)
  assert.notEqual(a, hex('a'))
  assert.notEqual(a, hex('b'))
  assert.notEqual(a, b)
})

test('作用域只按精确显示名与单目标确定', () => {
  const s = resolveScope(setup())
  assert.deepEqual(s, { main: 10, mainLabel: '隔离凭据实例（ID 10 · k1）', mainTarget: 20, side: 11, sideTarget: 21, adminId: 1 })
  const dup = setup()
  dup.instances.push({ id: 12, display_name: '隔离凭据实例', stable_key: 'k2', enabled: true })
  assert.throws(() => resolveScope(dup), /断言未通过/)
  const twoTargets = setup()
  twoTargets.targets.push({ id: 22, instance_id: 10, enabled: true })
  assert.throws(() => resolveScope(twoTargets), /断言未通过/)
  const disabled = setup()
  disabled.instances[1].enabled = false
  assert.throws(() => resolveScope(disabled), /断言未通过/)
})

test('Cookie 只看名称与属性', () => {
  assert.ok(cookieOk([{ name: 'api_manger_local_session', httpOnly: true, sameSite: 'Strict' }]))
  assert.ok(!cookieOk([{ name: 'api_manger_local_session', httpOnly: false, sameSite: 'Strict' }]))
  assert.ok(!cookieOk([{ name: 'api_manger_local_session', httpOnly: true, sameSite: 'Lax' }]))
  assert.ok(!cookieOk([{ name: 'other', httpOnly: true, sameSite: 'Strict' }]))
})

test('读取与回执只含白名单字段', () => {
  assert.ok(validReference(ref(1)))
  assert.ok(!validReference({ ...ref(1), extra: 1 }))
  assert.ok(validMeta({ status: 'empty', reference: null, write_status: 'enabled' }, 'empty', null))
  assert.ok(!validMeta({ status: 'empty', reference: null, write_status: 'validator_unconfigured' }, 'empty', null))
  assert.ok(validMeta({ status: 'present', reference: ref(2), write_status: 'enabled' }, 'present', ref(2)))
  assert.ok(!validMeta({ status: 'present', reference: ref(1), write_status: 'enabled' }, 'present', ref(2)))
  assert.ok(!validMeta({ status: 'present', reference: ref(2), write_status: 'enabled', note: 'x' }, 'present', ref(2)))
  assert.ok(validReceipt({ status: 'succeeded', operation_id: 3, reference: ref(1) }))
  assert.ok(!validReceipt({ status: 'succeeded', operation_id: 3, reference: ref(1), candidate: 'x' }))
  assert.ok(validRefusal({ status: 'rejected', operation_id: 4 }, 'rejected'))
  assert.ok(validRefusal({ status: 'forbidden', operation_id: null }, 'forbidden'))
  assert.ok(!validRefusal({ status: 'forbidden', operation_id: null, detail: 'x' }, 'forbidden'))
})

test('proof 形状精确且有上限', () => {
  const text = JSON.stringify({ slots: [slot], operations: [op] })
  assert.deepEqual(parseProof(text).slots[0], slot)
  assert.throws(() => parseProof(JSON.stringify({ slots: [], operations: [], extra: 1 })), /断言未通过/)
  assert.throws(() => parseProof(JSON.stringify({ slots: [{ ...slot, secret: 'x' }], operations: [] })), /断言未通过/)
  assert.throws(() => parseProof(JSON.stringify({ slots: [{ ...slot, row_write_marker: 'abc' }], operations: [] })), /断言未通过/)
  assert.throws(() => parseProof(JSON.stringify({ slots: [], operations: Array.from({ length: 65 }, () => op) })), /断言未通过/)
})

test('审计只增不改，越权后整体不变', () => {
  const before = { slots: [slot], operations: [op] }
  const rejected = { ...op, id: 2, expected_version: 1, committed_version: null, result: 'rejected' }
  const after = { slots: [slot], operations: [op, rejected] }
  assert.deepEqual(newOps(before, after), [rejected])
  assert.throws(() => newOps(after, before), /断言未通过/)
  assert.throws(() => newOps(before, { slots: [slot], operations: [{ ...op, result: 'changed' }, rejected] }), /断言未通过/)
  assert.ok(proofUnchanged(before, structuredClone(before)))
  assert.ok(!proofUnchanged(before, after))
  assert.equal(slotOf(before, 10, 20).id, 5)
  assert.equal(slotOf(before, 11, 21), null)
  const want = { actor: 1, instance: 10, target: 20, expected: 0, committed: 1, credential: 5 }
  assert.ok(auditMatches(op, want))
  assert.ok(!auditMatches(rejected, { ...want, expected: 1, committed: null }))
  assert.ok(auditMatches(rejected, { ...want, expected: 1, committed: null, result: 'rejected' }))
  assert.ok(!auditMatches({ ...op, actor_id: 2 }, want))
})
