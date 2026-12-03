// 同源 Cookie 凭据录入与轮换：仅固定候选的一次隔离路径。
// 不录 trace、截图、请求/响应正文、Cookie 值或候选；失败只打印阶段与已通过项数，不重试。
import { execFileSync } from 'node:child_process'
import { randomBytes } from 'node:crypto'
import { pathToFileURL } from 'node:url'
import { isDeepStrictEqual } from 'node:util'

export const ORIGIN = 'http://127.0.0.1:18086'
export const CRED = '/api/v1/access/credentials'
export const COOKIE_NAME = 'api_manger_local_session'
export const MAIN_NAME = '隔离凭据实例'
export const SIDE_NAME = '隔离凭据旁路实例'
const HEX64 = /^[0-9a-f]{64}$/
const SEED = 'target/debug/m2-seed'

// ===== 纯合同逻辑：可离线测试，不触碰浏览器、数据库或网络 =====
// 断言只抛固定文案，绝不携带被比较的值。
export function check(condition) {
  if (!condition) throw new Error('断言未通过')
}
const isRec = (v) => typeof v === 'object' && v !== null && !Array.isArray(v)
const isInt = (v) => Number.isSafeInteger(v) && v >= 0
export const onlyKeys = (v, keys) => isRec(v) && Object.keys(v).every((k) => keys.includes(k))
export const exactKeys = (v, keys) => onlyKeys(v, keys) && keys.every((k) => k in v)

// 只从当前进程环境读取三项：密码与两个独立候选；不读取任何密钥环变量。
export function readEnv(env) {
  if (env.GITHUB_ACTIONS !== 'true' || env.M2_ISOLATED_FIXTURE !== '1') return null
  const password = env.M2_FIXTURE_PASSWORD
  const v1 = env.M2_CREDENTIAL_CANDIDATE_V1
  const v2 = env.M2_CREDENTIAL_CANDIDATE_V2
  if (typeof password !== 'string' || password === '') return null
  if (!HEX64.test(v1 ?? '') || !HEX64.test(v2 ?? '') || v1 === v2) return null
  return { password, v1, v2 }
}

// 错误候选由当前进程独立随机生成，且不同于两个合法候选。
export function wrongCandidate(avoid) {
  for (let n = 0; n < 8; n += 1) {
    const value = randomBytes(32).toString('hex')
    if (!avoid.includes(value)) return value
  }
  throw new Error('断言未通过')
}

// proof 的精确形状：多余或缺失字段都视为失败；数量设上限，不把截断当证据。
const SLOT_KEYS = ['id', 'instance_id', 'target_id', 'purpose', 'version', 'row_write_marker']
const OP_KEYS = ['id', 'actor_id', 'credential_id', 'instance_id', 'target_id', 'purpose', 'expected_version', 'committed_version', 'result']
export function parseProof(text) {
  const data = JSON.parse(text)
  check(exactKeys(data, ['slots', 'operations']) && Object.keys(data).length === 2)
  check(Array.isArray(data.slots) && data.slots.length <= 16)
  check(Array.isArray(data.operations) && data.operations.length <= 64)
  for (const s of data.slots) {
    check(exactKeys(s, SLOT_KEYS) && Object.keys(s).length === SLOT_KEYS.length)
    check(isInt(s.id) && isInt(s.instance_id) && (s.target_id === null || isInt(s.target_id)))
    check(typeof s.purpose === 'string' && isInt(s.version))
    check(typeof s.row_write_marker === 'string' && /^[0-9]{1,20}$/.test(s.row_write_marker))
  }
  for (const o of data.operations) {
    check(exactKeys(o, OP_KEYS) && Object.keys(o).length === OP_KEYS.length)
    check(isInt(o.id) && isInt(o.actor_id) && isInt(o.credential_id) && isInt(o.instance_id))
    check((o.target_id === null || isInt(o.target_id)) && typeof o.purpose === 'string' && isInt(o.expected_version))
    check((o.committed_version === null || isInt(o.committed_version)) && /^[a-z_]{1,32}$/.test(o.result))
  }
  return data
}

// ===== 作用域、白名单与审计比较 =====
const REF_KEYS = ['id', 'purpose', 'scope', 'version']
const SCOPE_KEYS = ['instance_id', 'upstream_target_id']

export function validReference(ref) {
  return exactKeys(ref, REF_KEYS) && exactKeys(ref.scope, SCOPE_KEYS) && isInt(ref.id) && isInt(ref.version) && ref.purpose === 'model_test' && isInt(ref.scope.instance_id) && isInt(ref.scope.upstream_target_id)
}

// 只按 setup 响应里的精确显示名确定两个实例，各自恰好一个启用目标；名称重复或缺失即失败。
export function resolveScope(setup) {
  check(isRec(setup) && Array.isArray(setup.instances) && Array.isArray(setup.targets) && Array.isArray(setup.users))
  const one = (list) => {
    check(list.length === 1)
    return list[0]
  }
  const label = (i) => `${i.display_name}（ID ${i.id} · ${i.stable_key ?? '未映射稳定键'}）`
  const main = one(setup.instances.filter((i) => i.display_name === MAIN_NAME))
  const side = one(setup.instances.filter((i) => i.display_name === SIDE_NAME))
  check(main.enabled === true && side.enabled === true && main.id !== side.id)
  const mainTarget = one(setup.targets.filter((t) => t.instance_id === main.id))
  const sideTarget = one(setup.targets.filter((t) => t.instance_id === side.id))
  check(mainTarget.enabled === true && sideTarget.enabled === true)
  const admin = one(setup.users.filter((u) => u.login === 'm2_admin'))
  return { main: main.id, mainLabel: label(main), mainTarget: mainTarget.id, side: side.id, sideTarget: sideTarget.id, adminId: admin.id }
}

// 只检查名称、HttpOnly、SameSite；绝不读取或比较 Cookie 值。
export const cookieOk = (cookies) => cookies.some((c) => c.name === COOKIE_NAME && c.httpOnly === true && c.sameSite === 'Strict')

export function validMeta(body, status, ref) {
  if (!exactKeys(body, ['status', 'reference', 'write_status'])) return false
  if (body.status !== status || body.write_status !== 'enabled') return false
  if (ref === null) return body.reference === null
  return validReference(body.reference) && body.reference.id === ref.id && body.reference.version === ref.version
}
export const validReceipt = (b) => exactKeys(b, ['status', 'operation_id', 'reference']) && b.status === 'succeeded' && isInt(b.operation_id) && validReference(b.reference)
export const validRefusal = (b, status) => exactKeys(b, ['status', 'operation_id']) && b.status === status && (b.operation_id === null || isInt(b.operation_id))

// proof 快照：槽位按实例、目标、用途唯一定位；操作审计只增不改。
export function slotOf(proof, instanceId, targetId) {
  const list = proof.slots.filter((s) => s.instance_id === instanceId && s.target_id === targetId && s.purpose === 'model_test')
  check(list.length <= 1)
  return list[0] ?? null
}
export function newOps(before, after) {
  const n = before.operations.length
  check(after.operations.length >= n)
  check(isDeepStrictEqual(after.operations.slice(0, n), before.operations))
  return after.operations.slice(n)
}
// 越权或撤权后：槽位（含行写入标记）与操作审计整体不变。
export const proofUnchanged = (before, after) => isDeepStrictEqual(before, after)

// 白名单审计：未给 result 时要求不是 rejected；给了就必须精确相等。
export function auditMatches(op, want) {
  const resultOk = want.result === undefined ? op.result !== 'rejected' : op.result === want.result
  return resultOk && op.actor_id === want.actor && op.instance_id === want.instance && op.target_id === want.target && op.purpose === 'model_test' && op.expected_version === want.expected && op.committed_version === want.committed && (want.credential === undefined || op.credential_id === want.credential)
}

// ===== 浏览器流程：只在被直接执行时运行 =====
async function main() {
  const env = readEnv(process.env)
  if (!env) {
    console.error('隔离凭据路径拒绝启动：环境门禁不满足')
    process.exitCode = 1
    return
  }
  const { chromium, expect } = await import('@playwright/test')
  const { v1, v2 } = env
  const wrong = wrongCandidate([v1, v2])
  let stage = '启动'
  let passed = 0
  let browser
  let dialogs = 0
  let jsErrors = 0
  let external = 0
  const origins = new Set()
  const contexts = []
  const pass = () => { passed += 1 }
  const guard = setTimeout(() => {
    console.error(`凭据路径超时：${stage}；已通过 ${passed} 项，停止且不重跑`)
    process.exit(1)
  }, 52000)
  const fixedStop = () => {
    console.error(`凭据路径异步失败：${stage}；已通过 ${passed} 项，停止且不重跑`)
    process.exit(1)
  }
  process.on('unhandledRejection', fixedStop)
  process.on('uncaughtException', fixedStop)
  const readProof = () => parseProof(execFileSync(SEED, ['credential-proof'], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'], timeout: 5000 }))
  const seedMode = (mode) => { execFileSync(SEED, [mode], { stdio: 'ignore', timeout: 5000 }) }
  const hit = (r, method, path) => {
    const u = new URL(r.url())
    return r.request().method() === method && u.origin === ORIGIN && u.pathname === path
  }
  const isCredGet = (r, inst, target) => {
    if (!hit(r, 'GET', CRED)) return false
    const q = new URL(r.url()).searchParams
    return [...q.keys()].length === 3 && q.getAll('instance_id').length === 1 && q.get('instance_id') === String(inst) && q.getAll('target_id').length === 1 && q.get('target_id') === String(target) && q.getAll('purpose').length === 1 && q.get('purpose') === 'model_test'
  }
  const open = async () => {
    const context = await browser.newContext({ viewport: { width: 1280, height: 900 } })
    contexts.push(context)
    await context.route('**/*', (route) => {
      if (new URL(route.request().url()).origin !== ORIGIN) {
        external += 1
        return route.abort()
      }
      return route.continue()
    })
    const page = await context.newPage()
    page.setDefaultTimeout(4000)
    page.on('dialog', async (d) => { dialogs += 1; await d.dismiss() })
    page.on('pageerror', () => { jsErrors += 1 })
    page.on('request', (r) => { const u = new URL(r.url()); if (u.pathname.startsWith('/api/')) origins.add(u.origin) })
    return { context, page }
  }
  const login = async (page, account) => {
    await page.goto(ORIGIN)
    await expect(page.locator('#login-account')).toBeVisible()
    await page.locator('#login-account').fill(account)
    await page.locator('#login-secret').fill(process.env.M2_FIXTURE_PASSWORD)
    await page.getByRole('button', { name: '登录', exact: true }).click()
    await expect(page.getByRole('button', { name: '退出登录', exact: true })).toBeVisible()
  }
  const send = async (context, method, path, data) => {
    const r = await context.request.fetch(ORIGIN + path, { method, data, headers: { Origin: ORIGIN } })
    let body = null
    try { body = await r.json() } catch { body = null }
    return { status: r.status(), body }
  }
  try {
    browser = await chromium.launch()
    stage = '同源正式登录与 Cookie 属性'
    const admin = await open()
    const { page } = admin
    await login(page, 'm2_admin')
    check(cookieOk(await admin.context.cookies()))
    pass()
    stage = '进入设置与作用域确定'
    const setupReply = page.waitForResponse((r) => hit(r, 'GET', '/api/v1/access/setup'))
    await page.getByRole('button', { name: '设置', exact: true }).click()
    const setupResponse = await setupReply
    check(setupResponse.status() === 200)
    const scope = resolveScope(await setupResponse.json())
    await expect(page.getByRole('heading', { name: '安装设置', exact: true })).toBeVisible()
    pass()
    stage = '凭据页选择 model_test 并确认空槽'
    await page.getByRole('tab', { name: '凭据', exact: true }).click()
    await page.locator('#setup-cred-instance').selectOption({ label: scope.mainLabel })
    await page.locator('#setup-cred-purpose').selectOption('model_test')
    const emptyReply = page.waitForResponse((r) => isCredGet(r, scope.main, scope.mainTarget))
    await page.locator('#setup-cred-target').selectOption({ label: `目标 ID ${scope.mainTarget}` })
    const emptyResponse = await emptyReply
    check(emptyResponse.status() === 200 && emptyResponse.headers()['cache-control'] === 'no-store')
    check(validMeta(await emptyResponse.json(), 'empty', null))
    const stateBox = page.locator('section[aria-labelledby="setup-cred-state"]')
    await expect(stateBox).toContainText('待配置')
    await expect(stateBox).toContainText('验证器已启用')
    await expect(page.getByRole('heading', { name: '录入凭据', exact: true })).toBeVisible()
    const proof0 = readProof()
    check(proof0.slots.length === 0 && proof0.operations.length === 0)
    pass()
    stage = '录入：真实表单提交与白名单回执'
    const input = page.locator('#setup-cred-candidate')
    const mainSlot = (proof) => slotOf(proof, scope.main, scope.mainTarget)
    const submitForm = async (name, value, expectedBody, reread) => {
      const reply = page.waitForResponse((r) => hit(r, 'POST', CRED))
      reply.catch(() => {})
      const again = reread ? page.waitForResponse((r) => isCredGet(r, scope.main, scope.mainTarget)) : null
      again?.catch(() => {})
      const button = page.getByRole('button', { name, exact: true })
      await expect(button).toBeEnabled()
      await input.fill(value)
      await button.click()
      const response = await reply
      check(isDeepStrictEqual(response.request().postDataJSON(), expectedBody))
      check(response.headers()['cache-control'] === 'no-store')
      await expect(input).toHaveValue('')
      let body = null
      try { body = await response.json() } catch { body = null }
      let meta = null
      if (again) {
        const next = await again
        let metaBody = null
        try { metaBody = await next.json() } catch { metaBody = null }
        meta = { status: next.status(), body: metaBody }
      }
      return { status: response.status(), body, meta }
    }
    const createBody = { command: 'create', scope: { instance_id: scope.main, upstream_target_id: scope.mainTarget }, purpose: 'model_test', expected_version: 0, candidate: v1 }
    const created = await submitForm('录入', v1, createBody, true)
    check(created.status === 200 && validReceipt(created.body))
    const ref1 = created.body.reference
    check(ref1.version === 1 && ref1.scope.instance_id === scope.main && ref1.scope.upstream_target_id === scope.mainTarget)
    check(created.meta.status === 200 && validMeta(created.meta.body, 'present', ref1))
    await expect(stateBox).toContainText('已存在')
    await expect(stateBox).toContainText(`引用 ID ${ref1.id} · 版本 1`)
    await expect(page.getByRole('heading', { name: '轮换凭据', exact: true })).toBeVisible()
    const proof1 = readProof()
    const slot1 = mainSlot(proof1)
    check(proof1.slots.length === 1 && slot1 !== null && slot1.id === ref1.id && slot1.version === 1)
    const ops1 = newOps(proof0, proof1)
    check(ops1.length === 1 && auditMatches(ops1[0], { actor: scope.adminId, instance: scope.main, target: scope.mainTarget, expected: 0, committed: 1, credential: ref1.id }))
    pass()
    stage = '错误轮换：422 拒绝，槽位与行写入标记不变'
    const wrongBody = { command: 'rotate', reference: ref1, expected_version: 1, candidate: wrong }
    const rejected = await submitForm('轮换', wrong, wrongBody, false)
    check(rejected.status === 422 && validRefusal(rejected.body, 'rejected'))
    const errorBox = page.locator('#setup-cred-error')
    await expect(errorBox).toContainText('候选没有通过验证')
    const recheckReply = page.waitForResponse((r) => isCredGet(r, scope.main, scope.mainTarget))
    recheckReply.catch(() => {})
    await errorBox.getByRole('button', { name: '重新读取当前状态', exact: true }).click()
    const recheckResponse = await recheckReply
    check(recheckResponse.status() === 200 && validMeta(await recheckResponse.json(), 'present', ref1))
    await expect(stateBox).toContainText(`引用 ID ${ref1.id} · 版本 1`)
    const proof2 = readProof()
    check(proof2.slots.length === 1 && isDeepStrictEqual(mainSlot(proof2), slot1))
    const ops2 = newOps(proof1, proof2)
    check(ops2.length === 1 && auditMatches(ops2[0], { actor: scope.adminId, instance: scope.main, target: scope.mainTarget, expected: 1, committed: null, result: 'rejected', credential: ref1.id }))
    pass()
    stage = '合法轮换：同一引用推进到 v2'
    const rotateBody = { command: 'rotate', reference: ref1, expected_version: 1, candidate: v2 }
    const rotated = await submitForm('轮换', v2, rotateBody, true)
    check(rotated.status === 200 && validReceipt(rotated.body))
    const ref2 = rotated.body.reference
    check(ref2.id === ref1.id && ref2.version === 2 && ref2.scope.instance_id === scope.main && ref2.scope.upstream_target_id === scope.mainTarget)
    check(rotated.meta.status === 200 && validMeta(rotated.meta.body, 'present', ref2))
    await expect(stateBox).toContainText(`引用 ID ${ref2.id} · 版本 2`)
    const proof3 = readProof()
    const slot3 = mainSlot(proof3)
    check(proof3.slots.length === 1 && slot3 !== null && slot3.id === ref1.id && slot3.version === 2 && slot3.row_write_marker !== slot1.row_write_marker)
    const ops3 = newOps(proof2, proof3)
    check(ops3.length === 1 && auditMatches(ops3[0], { actor: scope.adminId, instance: scope.main, target: scope.mainTarget, expected: 1, committed: 2, credential: ref1.id }))
    pass()
    const fresh = () => wrongCandidate([v1, v2, wrong])
    const qs = (i, t, p) => `${CRED}?instance_id=${i}&target_id=${t}&purpose=${p}`
    const createFor = (i, t, p) => ({ command: 'create', scope: { instance_id: i, upstream_target_id: t }, purpose: p, expected_version: 0, candidate: fresh() })
    const refuse = async (context, method, path, data, status, code) => {
      const r = await send(context, method, path, data)
      check(r.status === status)
      if (code) check(validRefusal(r.body, code))
    }
    stage = '旁路实例、错配目标、其他用途：403 且无写入'
    await refuse(admin.context, 'POST', CRED, createFor(scope.side, scope.sideTarget, 'model_test'), 403, 'forbidden')
    await refuse(admin.context, 'GET', qs(scope.side, scope.sideTarget, 'model_test'), undefined, 403, 'forbidden')
    await refuse(admin.context, 'POST', CRED, createFor(scope.main, scope.sideTarget, 'model_test'), 403, 'forbidden')
    await refuse(admin.context, 'POST', CRED, createFor(scope.main, scope.mainTarget, 'upstream_admin'), 403, 'forbidden')
    await refuse(admin.context, 'GET', qs(scope.main, scope.mainTarget, 'upstream_admin'), undefined, 403, 'forbidden')
    check(proofUnchanged(proof3, readProof()))
    pass()
    stage = '读角色：真实登录、界面无设置、读写 403 且无写入'
    const reader = await open()
    await login(reader.page, 'm2_reader')
    await expect(reader.page.getByRole('button', { name: '设置', exact: true })).toHaveCount(0)
    await refuse(reader.context, 'POST', CRED, createFor(scope.main, scope.mainTarget, 'model_test'), 403, 'forbidden')
    await refuse(reader.context, 'GET', qs(scope.main, scope.mainTarget, 'model_test'), undefined, 403, 'forbidden')
    await refuse(reader.context, 'GET', '/api/v1/access/setup', undefined, 403)
    check(proofUnchanged(proof3, readProof()))
    await reader.context.close().catch(() => {})
    pass()
    stage = '撤销专用授权：页面读与写均 403 且无写入'
    seedMode('credential-revoke-grant')
    const deniedReply = page.waitForResponse((r) => isCredGet(r, scope.main, scope.mainTarget))
    deniedReply.catch(() => {})
    await stateBox.getByRole('button', { name: '重新读取', exact: true }).click()
    check((await deniedReply).status() === 403)
    await expect(stateBox).toContainText('没有执行这个操作的权限')
    await refuse(admin.context, 'POST', CRED, { command: 'rotate', reference: ref2, expected_version: 2, candidate: fresh() }, 403, 'forbidden')
    await refuse(admin.context, 'GET', qs(scope.main, scope.mainTarget, 'model_test'), undefined, 403, 'forbidden')
    check(proofUnchanged(proof3, readProof()))
    pass()
    stage = '登出后：401 且无写入'
    await page.getByRole('button', { name: '退出登录', exact: true }).click()
    await expect(page.locator('#login-account')).toBeVisible()
    await refuse(admin.context, 'POST', CRED, { command: 'rotate', reference: ref2, expected_version: 2, candidate: fresh() }, 401, 'unauthenticated')
    await refuse(admin.context, 'GET', qs(scope.main, scope.mainTarget, 'model_test'), undefined, 401, 'unauthenticated')
    check(proofUnchanged(proof3, readProof()))
    pass()
    stage = '无原生弹窗、无脚本错误、无外部请求、API 始终同源'
    check(dialogs === 0 && jsErrors === 0 && external === 0 && origins.size === 1 && origins.has(ORIGIN))
    pass()
    console.log(`凭据路径通过：${passed} 项`)
  } catch {
    console.error(`凭据路径失败阶段：${stage}；已通过 ${passed} 项，停止且不重跑`)
    process.exitCode = 1
  } finally {
    clearTimeout(guard)
    for (const context of contexts) await context.close().catch(() => {})
    await browser?.close().catch(() => {})
  }
}
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) await main()
