// 仅在隔离 CI 内运行：真实页面、同源代理与 Rust 服务，不拦截网络或伪造回执。
import { chromium, expect } from '@playwright/test'
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { bindExecutionJobs } from './m1-binding.mjs'
import { assertEnqueuePostCount } from './m1-post-count.mjs'

const OUTCOME_TEXT = { created: '新建任务', reused: '沿用任务', excluded: '排除' }

const origin = 'http://127.0.0.1:4173'
const token = process.env.API_MANGER_M1_SESSION
const workerPid = Number(process.env.M1_WORKER_PID)
assert.ok(token && Number.isInteger(workerPid) && workerPid > 0)
const browser = await chromium.launch()
const context = await browser.newContext({ viewport: { width: 1280, height: 900 } })
await context.addCookies([{
  name: 'api_manger_local_session',
  value: token,
  url: origin,
  httpOnly: true,
  sameSite: 'Strict',
}])
const page = await context.newPage()
page.setDefaultTimeout(5000)
let nativeDialogs = 0
page.on('dialog', async dialog => { nativeDialogs++; await dialog.dismiss() })
const jsErrors = []
page.on('pageerror', error => jsErrors.push(error.message))
const apiOrigins = new Set()
page.on('request', req => {
  const url = new URL(req.url())
  if (url.pathname.startsWith('/api/')) apiOrigins.add(url.origin)
})
// 全场景精确统计规则入队 POST；只记路径，不记录请求或业务正文。
const enqueuePosts = []
page.on('request', req => {
  if (req.method() !== 'POST') return
  const { pathname } = new URL(req.url())
  if (/^\/api\/v1\/intake\/rules\/[^/]+\/enqueue$/.test(pathname)) enqueuePosts.push(pathname)
})

async function api(path, data, method = data === undefined ? 'GET' : 'POST') {
  const response = await context.request.fetch(`${origin}/api/v1/${path}`, {
    method, data, headers: {
      Cookie: `api_manger_local_session=${token}`,
      Origin: 'http://127.0.0.1:8080',
    },
  })
  const body = await response.text()
  assert.ok(response.ok(), `${method} ${path}: HTTP ${response.status()} ${body.slice(0, 512)}`)
  return response.status() === 204 ? null : JSON.parse(body)
}
async function eventually(read, predicate) {
  let result
  await expect.poll(async () => {
    result = await read()
    return predicate(result)
  }, { timeout: 8000, intervals: [100, 200, 400] }).toBe(true)
  return result
}
async function loadToken() {
  const session = await api('auth/session')
  assert.equal(session.login, 'm1_ci_session')
  await expect(page.getByRole('heading', { name: '登录 API-Manger' })).toHaveCount(0)
}
/**
 * 受理后产品自动切到试测队列、关闭回执对话框并把焦点放到执行进度标题；
 * 进度面板用的就是同一个 202 回执，这里按真实界面断言这条分支，
 * 不再点只在已受理对话框里短暂出现的「查看执行进度」。
 */
async function assertEnteredExecution(execution) {
  await expect(page.getByRole('tab', { name: '试测队列', exact: true })).toHaveAttribute('aria-selected', 'true')
  const progress = page.getByRole('region', { name: /规则执行/ })
  await expect(progress).toBeVisible()
  await expect(progress.locator('dl dd').first()).toHaveText(new RegExp(`^\\d+ / ${execution.total}$`))
  await expect(page.locator('#execution-title')).toBeFocused()
  await expect(page.getByRole('button', { name: '查看执行进度', exact: true })).toHaveCount(0)
}
async function enqueue({ continuing = false, posts } = {}) {
  await page.getByRole('button', { name: '入队', exact: true }).click()
  const dialog = page.getByRole('dialog')
  await expect(dialog).toBeVisible()
  const receipt = page.waitForResponse(r => r.url().endsWith('/enqueue') && r.request().method() === 'POST')
  if (continuing) {
    // 同一规则版本的已受理回执会被保留；再次执行走显式换新键的「发起新的复核」。
    await expect(dialog).toContainText('已受理')
    await dialog.getByRole('button', { name: '发起新的复核', exact: true }).click()
  } else {
    await dialog.getByRole('button', { name: '确认入队', exact: true }).click()
  }
  const response = await receipt
  assert.equal(response.status(), 202)
  if (posts !== undefined) assertEnqueuePostCount(enqueuePosts, posts, continuing ? '新键入队受理' : '首轮入队受理')
  const body = await response.json()
  assert.equal(body.replayed, false)
  await assertEnteredExecution(body.execution)
  return body.execution
}

try {
  const site = await api('catalog/sites', { name: '隔离验收站', entry_url: 'https://m1-fixture.example.test' })
  const database = new URL(process.env.DATABASE_URL)
  assert.equal(database.hostname, '127.0.0.1')
  assert.equal(database.pathname, '/m1_fixture')
  execFileSync('psql', ['-X', '-v', 'ON_ERROR_STOP=1', '-v', `site=${site.id}`, database.href], {
    input: `WITH account AS (
      INSERT INTO catalog_upstream_accounts(site_id,display_name) VALUES(:'site','M1 fixture') RETURNING site_id,id
    ) INSERT INTO catalog_site_api_connections(site_id,account_id,envelope_scope,version,api_base_url,method,sealed,verified_at)
      SELECT site_id,id,'account',1,'https://connected.example.test','key',decode(repeat('ab',33),'hex'),clock_timestamp() FROM account;`,
  })
  const collected = await api(`catalog/sites/${site.id}/collect`, null, 'POST')
  assert.equal(collected.collection_state, 'collected')
  assert.equal(collected.version, site.version)
  await api(`catalog/sites/${site.id}/authorization`, { state: 'authorized' }, 'PUT')
  await api('catalog/tags', { key: 'm1_fixture', name: '隔离验收标签', category_key: 'codex' })
  const group = await api(`catalog/sites/${site.id}/groups`, {
    upstream_key: 'same-group', name: '同一上游分组', description: '仅模拟数据', listed: true,
  })
  await api(`catalog/groups/${group.id}/classification`, {
    expected_version: 1, category_key: 'codex', tag_keys: ['m1_fixture'],
  }, 'PUT')
  const lines = []
  // 首尾两个模型属于同一上游分组，另有一个明确超价的模型。
  for (const [key, name, nominal] of [
    ['simulation/pass', '首模型通过', '2'],
    ['simulation/expensive', '超价排除', '4'],
    ['simulation/fail', '尾模型失败', '2'],
  ]) {
    const line = await api(`catalog/groups/${group.id}/lines`, { model_key: key, model_name: name, listed: true })
    await api(`catalog/lines/${line.id}/quote`, {
      expected_version: 1, quote: { nominal_multiplier: nominal, paid_cny: '1', credited_usd: '10',
        already_effective: false, currency: 'CNY', billing_unit: 'token_reference',
        checked_at: new Date().toISOString(), valid_until: new Date(Date.now() + 3600000).toISOString() },
    })
    lines.push(line)
  }
  const plan = { key: 'm1_ci', version: 1, executor: 'deterministic_simulation', rounds: 3,
    checks: ['availability', 'text_authenticity'] }
  let rule = await api('intake/rules', { name: '隔离验收规则', enabled: false, tag_keys: ['m1_fixture'],
    match_mode: 'any', allow_suggested_tags: false, max_multiplier: '0.25', plan,
    target: { instance_id: 'fixture-only', group_id: 'no-downstream' } })
  const { id, version, deleted, ...spec } = rule
  rule = await api(`intake/rules/${id}`, { expected_version: version, rule: { ...spec, enabled: true } }, 'PUT')
  await page.goto(origin)
  // Tab 真正遍历导航，Enter 激活；检查浏览器焦点与可见轮廓。
  for (let n = 0; n < 12; n++) {
    await page.keyboard.press('Tab')
    if (await page.getByRole('button', { name: '渠道与分组', exact: true }).evaluate(el => el === document.activeElement)) break
  }
  const nav = page.getByRole('button', { name: '渠道与分组', exact: true })
  await expect(nav).toBeFocused()
  assert.ok(await nav.evaluate(el => {
    const css = getComputedStyle(el)
    return el.matches(':focus-visible') && (parseFloat(css.outlineWidth) > 0 || css.boxShadow !== 'none')
  }), '导航键盘焦点必须可见')
  await page.keyboard.press('Enter')
  await loadToken()
  await page.getByRole('tab', { name: '模型目录', exact: true }).click()
  const firstRow = page.getByRole('row').filter({ hasText: '首模型通过' })
  await expect(firstRow).toContainText('0.2×')
  const eligibility = await api(`catalog/lines/${lines[0].id}/eligibility?max_multiplier=0.25`)
  assert.equal(eligibility.eligible, true)
  assert.equal(eligibility.quote.effective_multiplier, '0.2')
  console.log('已证实：真实目录加载分组模型；2× × 1/10 = 0.20×，资格一致')

  await page.getByRole('button', { name: '渠道入库', exact: true }).click()
  await expect(page.getByRole('heading', { name: '渠道入库', exact: true })).toBeVisible()
  await loadToken()
  const before = await api('intake/jobs')
  await expect(page.getByText('隔离验收规则', { exact: true })).toBeVisible()
  const previewButton = page.getByRole('button', { name: '预览', exact: true })
  await expect(previewButton).toBeEnabled()
  const previewPath = `/api/v1/intake/rules/${encodeURIComponent(id)}/preview`
  const isPreview = req => req.method() === 'POST' && new URL(req.url()).pathname === previewPath
  const logPreview = req => { if (isPreview(req)) console.log('规则预览 POST 已发出') }
  const logFailure = req => { if (isPreview(req)) console.log('规则预览 POST 网络失败或取消') }
  page.on('request', logPreview)
  page.on('requestfailed', logFailure)
  const [previewReply] = await Promise.all([
    page.waitForResponse(r => isPreview(r.request())),
    previewButton.click(),
  ])
  page.off('request', logPreview)
  page.off('requestfailed', logFailure)
  assert.equal(previewReply.status(), 200)
  const preview = await previewReply.json()
  assert.equal(preview.rule_id, id)
  assert.equal(preview.page, 1)
  assert.equal(preview.eligible_models, 2)
  assert.equal(preview.blocked_models, 1)
  await expect(page.getByRole('dialog')).toContainText('multiplier_exceeded')
  assert.equal((await api('intake/jobs')).total, before.total)
  await page.getByRole('dialog').getByRole('button', { name: '关闭', exact: true }).click()
  console.log('已证实：真实预览合格 2/排除 1，预览前后任务数不变')

  await page.getByRole('button', { name: '渠道入库', exact: true }).click()
  await expect(page.getByRole('heading', { name: '渠道入库', exact: true })).toBeVisible()
  await loadToken()
  const execution = await enqueue({ posts: 1 })
  await eventually(() => api(`intake/executions/${execution.id}`), x => x.status === 'completed')
  const jobs = await eventually(() => api('intake/jobs'), x => x.items.length === 2 && x.items.every(j => ['failed', 'passed_pending_confirmation'].includes(j.status)))
  const passed = jobs.items.find(j => j.candidate.model_key === 'simulation/pass')
  const failed = jobs.items.find(j => j.candidate.model_key === 'simulation/fail')
  assert.equal(passed.candidate.group_id, failed.candidate.group_id)
  assert.equal(passed.status, 'passed_pending_confirmation')
  assert.equal(passed.completed_rounds, 3)
  assert.equal(failed.status, 'failed')
  assert.equal(failed.completed_rounds, 2)
  assert.ok(jobs.items.every(j => j.simulated && j.evidence.every(e => e.simulated)))
  // 首轮 202 的 execution.id：正式明细逐行 job_id 必须与同一执行的两条真实队列任务一一对应，
  // 再与同一执行的面板表格逐行核对，缺 ID、错绑、换行、跨执行都会被拒绝。
  const detail = await api(`intake/executions/${execution.id}/items`)
  assert.equal(detail.items.length, 3)
  const bindings = bindExecutionJobs({
    execution,
    items: detail.items,
    jobs: jobs.items,
    expected: [
      { lineId: lines[0].id, modelKey: 'simulation/pass', outcome: 'created' },
      { lineId: lines[1].id, modelKey: 'simulation/expensive', outcome: 'excluded' },
      { lineId: lines[2].id, modelKey: 'simulation/fail', outcome: 'created' },
    ],
  })
  const progress = page.getByRole('region', { name: /规则执行/ })
  for (const binding of bindings) {
    const row = progress.getByRole('row').filter({ hasText: binding.lineId })
    await expect(row).toHaveCount(1)
    await expect(row.locator('td').nth(0)).toHaveText(binding.lineId)
    await expect(row.locator('td').nth(1)).toHaveText(OUTCOME_TEXT[binding.outcome])
    await expect(row.locator('td').nth(2)).toHaveText(binding.jobId ?? '—')
  }
  console.log('已证实：execution.id 的正式 job_id 与队列任务、面板逐行一一对应')
  assertEnqueuePostCount(enqueuePosts, 1, '首轮执行读取完成')
  await expect(page.getByRole('region', { name: /规则执行/ })).toContainText('范围已遍历')
  await page.getByRole('button', { name: '刷新', exact: true }).click()
  await page.getByRole('button', { name: /展开.*simulation\/pass.*逐轮结果/ }).click()
  await expect(page.getByText('第 3 轮', { exact: true })).toBeVisible()
  await expect(page.getByText(/未绑定、未同步到任何下游实例/)).toBeVisible()
  await page.getByRole('button', { name: /展开.*simulation\/fail.*逐轮结果/ }).click()
  await expect(page.getByText('simulation_expected_failure', { exact: true }).first()).toBeVisible()
  console.log('已证实：管理端 202 入队、执行进度、同组一过一不过、3/2 轮及失败回执，成功仅待确认')

  // 暂停隔离 Worker，确保授权变化发生在受理后、处理前，不靠调度竞争。
  process.kill(workerPid, 'SIGSTOP')
  await page.getByRole('tab', { name: '规则与预览', exact: true }).click()
  const intercepted = await enqueue({ continuing: true, posts: 2 })
  assert.notEqual(intercepted.id, execution.id)
  await api(`catalog/sites/${site.id}/authorization`, { state: 'expired' }, 'PUT')
  process.kill(workerPid, 'SIGCONT')
  await eventually(() => api(`intake/executions/${intercepted.id}`), x => x.status === 'completed')
  const items = await api(`intake/executions/${intercepted.id}/items`)
  assert.equal(items.items.length, 3)
  assert.ok(items.items.every(x => x.outcome === 'excluded' && x.reasons.includes('site_unauthorized')))
  await expect(page.getByRole('region', { name: /规则执行/ })).toContainText('授权')
  console.log('已证实：202 后授权变更，真实 Worker 重新复核并逐模型排除 site_unauthorized')
  assertEnqueuePostCount(enqueuePosts, 2, '撤权复核读取完成')

  // 已受理回执重开时，「查看执行进度」仍回到同一次执行，且整个场景不得新增入队请求。
  // 产品重开只复用已加载的执行数据（goToExecution 不发新 GET），
  // 因此用对话框关闭、页签选中与标题聚焦这些已完成行为作为计数边界。
  assertEnqueuePostCount(enqueuePosts, 2, '重开前')
  await page.getByRole('tab', { name: '规则与预览', exact: true }).click()
  await page.getByRole('button', { name: '入队', exact: true }).click()
  const handedOff = page.getByRole('dialog')
  await expect(handedOff).toContainText('已受理')
  assertEnqueuePostCount(enqueuePosts, 2, '重开回执打开后')
  await handedOff.getByRole('button', { name: '查看执行进度', exact: true }).click()
  await expect(page.getByRole('tab', { name: '试测队列', exact: true })).toHaveAttribute('aria-selected', 'true')
  await expect(page.getByRole('region', { name: /规则执行/ })).toContainText('授权')
  await expect(page.locator('#execution-title')).toBeFocused()
  assertEnqueuePostCount(enqueuePosts, 2, '查看执行进度完成后')
  console.log('已证实：已受理回执重开时「查看执行进度」回到同一次执行，且没有新增入队请求')

  await api(`catalog/sites/${site.id}/authorization`, { state: 'authorized' }, 'PUT')
  await page.getByRole('tab', { name: '规则与预览', exact: true }).click()
  await page.getByRole('button', { name: '停用', exact: true }).click()
  await expect(page.getByRole('button', { name: '启用', exact: true })).toBeVisible()
  await page.setViewportSize({ width: 390, height: 844 })
  await page.getByRole('button', { name: '渠道与分组', exact: true }).click()
  // 「模型」汇总页每行只有「看分组」；手动加入试测在单模型详情的线路行里，需先进入该模型。
  await page.getByRole('button', { name: '查看 首模型通过 的线路详情', exact: true }).click()
  await page.getByRole('button', { name: '把 首模型通过 手动加入试测', exact: true }).click()
  const manual = page.getByRole('dialog', { name: '手动加入试测', exact: true })
  await expect(manual).toContainText('当前折算倍率 0.2×')
  await manual.getByLabel('方案键', { exact: true }).fill('m1_manual_ci')
  const manualReply = page.waitForResponse(r => r.url().endsWith('/jobs/manual') && r.request().method() === 'POST')
  await manual.getByRole('button', { name: '加入试测', exact: true }).click()
  const manualResult = await (await manualReply).json()
  assert.equal(manualResult.items.length, 1)
  assert.equal(manualResult.excluded.length, 0)
  await expect(manual).toContainText('已为该模型创建独立任务')
  const box = await manual.boundingBox()
  assert.ok(box && box.x >= 0 && box.x + box.width <= 391, '窄屏对话框应落在视口内')
  const manualJob = await eventually(() => api(`intake/jobs/${manualResult.items[0].job.id}`), x => x.status === 'passed_pending_confirmation')
  assert.equal(manualJob.source, 'manual')
  assert.equal(manualJob.completed_rounds, 3)
  assertEnqueuePostCount(enqueuePosts, 2, '人工哨兵完成')
  assert.equal(nativeDialogs, 0)
  assert.deepEqual(jsErrors, [])
  assert.deepEqual([...apiOrigins], [origin])
  // 关 context 前最后核对：完整场景（含重开读取与人工哨兵之后）仍恰好两次入队 POST。
  assertEnqueuePostCount(enqueuePosts, 2, '场景收尾')
  console.log('已证实：规则停用后目录手动试测仍生效，390px 对话框可操作，无原生弹窗，所有 API 同源')
} finally {
  // 即使断言失败也恢复 Worker，让外层 TERM 清理可以完成；不记录 trace/令牌。
  try { process.kill(workerPid, 'SIGCONT') } catch { /* 外层可能已清理 */ }
  await context.close()
  await browser.close()
}
