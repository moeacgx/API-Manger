// 同源 Cookie 下的分类配置、显式分析、个人收藏与同模型低倍率：仅隔离合成夹具的一次路径。
// 不启动服务/数据库/种子、不录 trace/截图/请求正文、不回显凭据或原始 DTO；
// 失败只打印固定阶段与已通过项数，停止且不重试写命令。
import assert from 'node:assert/strict'
import { pathToFileURL } from 'node:url'

export const TOTAL_BUDGET_MS = 55000
export const ACTION_TIMEOUT_MS = 4000
export const COOKIE_NAME = 'api_manger_local_session'
export const SITE_NAME = '隔离验收站'
export const SITE_ENTRY = 'https://m2-fixture.example.test'
export const GROUP_NAME = '同一上游分组'
export const TAG_KEY = 'm2_fixture'
export const TAG_NAME = '隔离标签'
export const CHEAP_GROUP = '隔离低倍率组'
export const STALE_GROUP = '隔离过期倍率组'
export const CHEAP_MULTIPLIER = '0.10'
export const STALE_MULTIPLIER = '0.05'
export const BASE_MULTIPLIER = '0.20'
export const PROBE_NAME = '隔离路径标签'
export const PASS_MODEL = 'simulation/pass'
const LOOPBACK_HOSTS = new Set(['127.0.0.1'])

function fail() {
  throw new Error('断言未通过')
}

// ===== 纯合同逻辑：可离线测试，不触碰浏览器、数据库或网络 =====
export const isRecord = (v) => typeof v === 'object' && v !== null && !Array.isArray(v)
export const exactKeys = (v, keys) =>
  isRecord(v) &&
  Object.keys(v).length === keys.length &&
  keys.every((k) => Object.prototype.hasOwnProperty.call(v, k))

// 只接受显式隔离入口与本次合成凭据：回环 HTTP、精确主机与端口，无路径、查询、片段或用户信息。
export function readEnv(env) {
  if (!isRecord(env) || env.M2_ISOLATED_FIXTURE !== '1') return null
  const secret = env.M2_FIXTURE_PASSWORD
  const raw = env.M2_CATALOG_TAXONOMY_ORIGIN
  if (typeof secret !== 'string' || secret === '') return null
  if (typeof raw !== 'string' || raw === '') return null
  let url
  try {
    url = new URL(raw)
  } catch {
    return null
  }
  if (url.protocol !== 'http:' || !LOOPBACK_HOSTS.has(url.hostname) || url.port === '') return null
  if (url.username !== '' || url.password !== '' || url.search !== '' || url.hash !== '') return null
  if (url.pathname !== '/') return null
  if (raw !== `${url.protocol}//${url.host}`) return null
  return { origin: raw, secret }
}

// 服务端十进制等价表示（0.1 与 0.10）视为同一值；只做字符串规范化，不转浮点。
export function decimalText(value) {
  if (typeof value !== 'string') fail()
  const match = /^(-?)(\d+)(?:\.(\d+))?$/.exec(value)
  if (!match) fail()
  const fraction = (match[3] ?? '').replace(/0+$/, '')
  const integer = match[2].replace(/^0+(?=\d)/, '')
  const sign = match[1] === '-' && (integer !== '0' || fraction !== '') ? '-' : ''
  return `${sign}${integer}${fraction ? `.${fraction}` : ''}`
}

export function sameDecimal(actual, expected) {
  try {
    return decimalText(actual) === decimalText(expected)
  } catch {
    return false
  }
}

const RULE_KEYS = ['kind', 'key', 'category_key', 'version', 'configuration']
const CONFIG_KEYS = [
  'name',
  'description',
  'match_prompt',
  'exclude_prompt',
  'positive_examples',
  'negative_examples',
  'active',
]

export function validRule(rule) {
  return (
    exactKeys(rule, RULE_KEYS) &&
    (rule.kind === 'category' || rule.kind === 'tag') &&
    typeof rule.key === 'string' &&
    rule.key.length > 0 &&
    (rule.category_key === null || typeof rule.category_key === 'string') &&
    Number.isSafeInteger(rule.version) &&
    rule.version >= 1 &&
    isRecord(rule.configuration) &&
    exactKeys(rule.configuration, [...CONFIG_KEYS,
      ...['include_keywords', 'exclude_keywords', 'group_match'].filter(key => Object.hasOwn(rule.configuration, key)),
    ]) &&
    ['include_keywords', 'exclude_keywords'].every(key => rule.configuration[key] === undefined ||
      (Array.isArray(rule.configuration[key]) && rule.configuration[key].every(word => typeof word === 'string'))) &&
    (rule.configuration.group_match === undefined || (
      exactKeys(rule.configuration.group_match, ['scope', 'field', 'mode', 'priority']) &&
      Array.isArray(rule.configuration.group_match.scope) &&
      rule.configuration.group_match.scope.every(word => typeof word === 'string') &&
      ['both', 'name', 'desc'].includes(rule.configuration.group_match.field) &&
      ['any', 'all'].includes(rule.configuration.group_match.mode) &&
      Number.isInteger(rule.configuration.group_match.priority) &&
      rule.configuration.group_match.priority >= 1 && rule.configuration.group_match.priority <= 100
    )) &&
    typeof rule.configuration.name === 'string' &&
    typeof rule.configuration.description === 'string' &&
    typeof rule.configuration.match_prompt === 'string' &&
    typeof rule.configuration.exclude_prompt === 'string' &&
    Array.isArray(rule.configuration.positive_examples) &&
    rule.configuration.positive_examples.every((v) => typeof v === 'string') &&
    Array.isArray(rule.configuration.negative_examples) &&
    rule.configuration.negative_examples.every((v) => typeof v === 'string') &&
    typeof rule.configuration.active === 'boolean'
  )
}

export function validTaxonomy(body) {
  return (
    isRecord(body) &&
    exactKeys(body, ['policy', 'public_variables', 'own_variable', 'provider', 'schema',
      ...(Object.hasOwn(body, 'tag_agent_enabled') ? ['tag_agent_enabled'] : []),
    ]) && (body.tag_agent_enabled === undefined || typeof body.tag_agent_enabled === 'boolean') &&
    exactKeys(body.policy, ['version', 'template', 'rules']) &&
    Number.isSafeInteger(body.policy.version) &&
    body.policy.version >= 1 &&
    typeof body.policy.template === 'string' &&
    Array.isArray(body.policy.rules) &&
    body.policy.rules.every(validRule) &&
    Array.isArray(body.public_variables) &&
    body.public_variables.every((v) => typeof v === 'string') &&
    typeof body.own_variable === 'string' &&
    body.provider === 'deterministic_fixture' &&
    typeof body.schema === 'string'
  )
}

const FAVORITE_KEYS = ['site_id', 'name', 'entry_url', 'collected', 'created_at']

export function validFavoritePage(body) {
  return (
    exactKeys(body, ['items', 'next_after', 'limit']) &&
    Array.isArray(body.items) &&
    body.items.every(
      (item) =>
        exactKeys(item, FAVORITE_KEYS) &&
        typeof item.site_id === 'string' &&
        typeof item.name === 'string' &&
        typeof item.entry_url === 'string' &&
        typeof item.collected === 'boolean' &&
        typeof item.created_at === 'string',
    ) &&
    (body.next_after === null || typeof body.next_after === 'string') &&
    Number.isSafeInteger(body.limit)
  )
}

const ANALYSIS_KEYS = [
  'context_digest',
  'schema',
  'site_id',
  'group_id',
  'group_version',
  'policy_version',
  'decisions',
]
const DECISION_KEYS = ['kind', 'key', 'rule_version', 'verdict', 'confidence', 'reason', 'evidence_keys']

export function validDecision(decision) {
  return (
    exactKeys(decision, DECISION_KEYS) &&
    (decision.kind === 'category' || decision.kind === 'tag') &&
    typeof decision.key === 'string' &&
    Number.isSafeInteger(decision.rule_version) &&
    ['match', 'no_match', 'insufficient'].includes(decision.verdict) &&
    Number.isSafeInteger(decision.confidence) &&
    decision.confidence >= 0 &&
    decision.confidence <= 100 &&
    typeof decision.reason === 'string' &&
    Array.isArray(decision.evidence_keys) &&
    decision.evidence_keys.every((v) => typeof v === 'string')
  )
}

export function validAnalyze(body) {
  return (
    exactKeys(body, ['outcome', 'request_id', 'provider', 'measured', 'response', 'receipt']) &&
    (body.outcome === 'recorded' || body.outcome === 'already_recorded') &&
    typeof body.request_id === 'string' &&
    body.provider === 'deterministic_fixture' &&
    body.measured === false &&
    exactKeys(body.response, ANALYSIS_KEYS) &&
    Array.isArray(body.response.decisions) &&
    body.response.decisions.every(validDecision) &&
    exactKeys(body.receipt, ['id', 'expires_at']) &&
    typeof body.receipt.id === 'string' &&
    typeof body.receipt.expires_at === 'string'
  )
}

export function validPreview(body) {
  if (!exactKeys(body, ['preview', 'provider', 'measured'])) return false
  if (body.provider !== 'deterministic_fixture' || body.measured !== false) return false
  const preview = body.preview
  if (!isRecord(preview)) return false
  if (typeof preview.context_digest !== 'string' || typeof preview.contract !== 'string') return false
  if (!Array.isArray(preview.instructions)) return false
  if (typeof preview.issued_at !== 'string' || typeof preview.expires_at !== 'string') return false
  const data = preview.data
  if (!isRecord(data)) return false
  if (typeof data.schema !== 'string' || typeof data.site_id !== 'string' || typeof data.group_id !== 'string') {
    return false
  }
  if (!Number.isSafeInteger(data.site_version) || !Number.isSafeInteger(data.group_version)) return false
  if (data.confirmed_category_key !== null && typeof data.confirmed_category_key !== 'string') return false
  if (!Array.isArray(data.confirmed_tag_keys) || !data.confirmed_tag_keys.every((v) => typeof v === 'string')) {
    return false
  }
  if (!Array.isArray(data.models) || !Array.isArray(data.evidence)) return false
  return isRecord(data.policy) && Number.isSafeInteger(data.policy.version) && Array.isArray(data.policy.rules)
}

// 离线夹具对每条规则都给出 insufficient/0 且没有证据；缺证据不得显示通过。
export function allInsufficient(output) {
  return (
    isRecord(output) &&
    Array.isArray(output.decisions) &&
    output.decisions.length > 0 &&
    output.decisions.every(
      (d) =>
        d.verdict === 'insufficient' &&
        d.confidence === 0 &&
        Array.isArray(d.evidence_keys) &&
        d.evidence_keys.length === 0,
    )
  )
}

async function main() {
  const env = readEnv(process.env)
  if (!env) {
    console.error('隔离分类路径拒绝：需要 M2_ISOLATED_FIXTURE=1、M2_FIXTURE_PASSWORD 与显式回环入口')
    process.exitCode = 1
    return
  }
  const { origin, secret } = env
  const { chromium, expect: baseExpect } = await import('@playwright/test')
  const expect = baseExpect.configure({ timeout: ACTION_TIMEOUT_MS })

  let stage = '启动'
  let probeKey = ''
  let passed = 0
  let browser
  let dialogs = 0
  let jsErrors = 0
  let external = 0
  let analysisPosts = 0
  let previewGets = 0
  const origins = new Set()
  const contexts = []
  const pass = () => {
    passed += 1
    console.log(`通过：${stage}`)
  }
  // 非阻断 UI 观察：失败只记固定标签，不改变整体结果、不输出数据。
  const soft = async (label, fn) => {
    try {
      await fn()
    } catch {
      console.log(`非阻断未确认：${label}`)
    }
  }
  const fixedStop = () => {
    process.exitCode = 1
    for (const context of contexts) context.close().catch(() => {})
    browser?.close().catch(() => {})
  }
  const guard = setTimeout(fixedStop, TOTAL_BUDGET_MS - 5000)
  process.on('unhandledRejection', fixedStop)
  process.on('uncaughtException', fixedStop)

  const hit = (response, method, pathname) => {
    const url = new URL(response.url())
    return response.request().method() === method && url.origin === origin && url.pathname === pathname
  }
  const open = async () => {
    const context = await browser.newContext({ viewport: { width: 1280, height: 900 } })
    contexts.push(context)
    await context.route('**/*', (route) => {
      if (new URL(route.request().url()).origin !== origin) {
        external += 1
        return route.abort()
      }
      return route.continue()
    })
    const page = await context.newPage()
    page.setDefaultTimeout(ACTION_TIMEOUT_MS)
    page.on('dialog', async (dialog) => {
      dialogs += 1
      await dialog.dismiss()
    })
    page.on('pageerror', () => {
      jsErrors += 1
    })
    page.on('request', (request) => {
      const url = new URL(request.url())
      if (url.pathname.startsWith('/api/')) origins.add(url.origin)
      if (request.method() === 'POST' && url.pathname.endsWith('/taxonomy/analyses')) analysisPosts += 1
      if (request.method() === 'GET' && url.pathname.endsWith('/taxonomy/preview')) previewGets += 1
    })
    return { context, page }
  }
  const login = async (page, account) => {
    await page.goto(origin)
    await expect(page.locator('#login-account')).toBeVisible()
    await page.locator('#login-account').fill(account)
    await page.locator('#login-secret').fill(secret)
    await page.getByRole('button', { name: '登录', exact: true }).click()
    await expect(page.getByRole('button', { name: '渠道与分组', exact: true })).toBeVisible()
  }
  const read = async (context, path) => {
    const response = await context.request.get(`${origin}${path}`)
    assert.equal(response.status(), 200)
    return response.json()
  }
  const multiplierOf = (text) => {
    const match = /(\d+(?:\.\d+)?)×/.exec(text)
    return match ? match[1] : null
  }

  try {
    browser = await chromium.launch()

    stage = '管理员同源登录'
    const admin = await open()
    await login(admin.page, 'm2_admin')
    const cookies = await admin.context.cookies()
    assert.ok(cookies.some((c) => c.name === COOKIE_NAME && c.httpOnly && c.sameSite === 'Strict'))
    pass()

    stage = '进入渠道与分组'
    await admin.page.getByRole('button', { name: '渠道与分组', exact: true }).click()
    await expect(admin.page.getByRole('tab', { name: '模型', exact: true })).toBeVisible()
    pass()

    stage = '分类配置与公共模板读取'
    const taxonomyReply = admin.page.waitForResponse((r) => hit(r, 'GET', '/api/v1/catalog/taxonomy'))
    await admin.page.getByRole('button', { name: '标签规则', exact: true }).click()
    const taxonomyResponse = await taxonomyReply
    assert.equal(taxonomyResponse.status(), 200)
    const taxonomy = await taxonomyResponse.json()
    assert.ok(validTaxonomy(taxonomy))
    const policyBefore = taxonomy.policy.version
    const dialog = admin.page.getByRole('dialog', { name: '标签规则', exact: true })
    await expect(dialog).toBeVisible()
    await expect(dialog).toContainText('匹配规则')
    await dialog.getByText('高级设置与历史', { exact: true }).click()
    await expect(dialog).toContainText('公共模板')
    await expect(dialog.getByLabel('公共模板', { exact: true })).toHaveValue(taxonomy.policy.template)
    const tagRule = taxonomy.policy.rules.find((r) => r.kind === 'tag' && r.key === TAG_KEY)
    assert.ok(tagRule && tagRule.category_key === 'codex' && tagRule.configuration.name === TAG_NAME)
    await expect(dialog).toContainText(TAG_NAME)
    await expect(dialog).not.toContainText(TAG_KEY)
    pass()

    stage = '规则版本与正反例可读'
    await dialog.getByRole('button', { name: `编辑 ${TAG_NAME}`, exact: true }).click()
    const editForm = dialog.getByRole('form', { name: '编辑标签', exact: true })
    await expect(editForm).toBeVisible()
    assert.equal(await editForm.locator('#rule-key').count(), 0)
    assert.equal(await editForm.locator('#rule-parent').count(), 0)
    await expect(editForm).not.toContainText(TAG_KEY)

    await expect(editForm.getByLabel('正例（每行一条）', { exact: true })).toHaveValue(
      tagRule.configuration.positive_examples.join('\n'),
    )
    await expect(editForm.getByLabel('反例（每行一条）', { exact: true })).toHaveValue(
      tagRule.configuration.negative_examples.join('\n'),
    )
    await editForm.getByRole('button', { name: '取消', exact: true }).click()
    pass()

    stage = '合成标签维护提交与回读'
    await dialog.getByRole('button', { name: '新增标签', exact: true }).click()
    const createForm = dialog.getByRole('form', { name: '新增标签', exact: true })
    await expect(createForm).toBeVisible()
    await createForm.getByRole('button', { name: 'Codex', exact: true }).click()
    await createForm.locator('#rule-name').fill(PROBE_NAME)
    await createForm.locator('#rule-include-keywords').fill('隔离')
    await createForm.getByText('更多条件', { exact: true }).click()
    await createForm.locator('#rule-description').fill('隔离路径合成标签')
    await createForm.locator('#rule-positive').fill('隔离正例')
    await createForm.locator('#rule-negative').fill('隔离反例')
    await createForm.getByRole('button', { name: '下一步', exact: true }).click()
    const createReply = admin.page.waitForResponse((r) => hit(r, 'POST', '/api/v1/catalog/taxonomy/rules'))
    const overviewReply = admin.page.waitForResponse((r) => hit(r, 'GET', '/api/v1/catalog/taxonomy'))
    const historyReply = admin.page.waitForResponse((r) => {
      if (!hit(r, 'GET', '/api/v1/catalog/taxonomy/history')) return false
      return new URL(r.url()).searchParams.get('after_revision') === '0'
    })
    await createForm.getByRole('button', { name: '保存规则', exact: true }).click()
    const createResponse = await createReply
    assert.equal(createResponse.status(), 201)
    const sent = createResponse.request().postDataJSON()
    assert.deepEqual(Object.keys(sent).sort(), [
      'category_key',
      'configuration',
      'expected_policy_version',
      'key',
      'kind',
    ])
    assert.equal(sent.expected_policy_version, policyBefore)
    assert.equal(sent.kind, 'tag')
    assert.match(sent.key, /^r_[0-9a-f]{32}$/)
    probeKey = sent.key
    assert.equal(sent.category_key, 'codex')
    assert.deepEqual(sent.configuration, {
      name: PROBE_NAME,
      description: '隔离路径合成标签',
      include_keywords: ['隔离'],
      exclude_keywords: [],
      group_match: { scope: [], field: 'both', mode: 'any', priority: 50 },
      match_prompt: '',
      exclude_prompt: '',
      positive_examples: ['隔离正例'],
      negative_examples: ['隔离反例'],
      active: true,
    })
    const overviewResponse = await overviewReply
    assert.equal(overviewResponse.status(), 200)
    const after = await overviewResponse.json()
    assert.ok(validTaxonomy(after))
    assert.equal(after.policy.version, policyBefore + 1)
    const probe = after.policy.rules.find((r) => r.kind === 'tag' && r.key === probeKey)
    assert.ok(
      probe &&
        probe.category_key === 'codex' &&
        probe.version === 1 &&
        probe.configuration.name === PROBE_NAME &&
        probe.configuration.active === true,
    )
    const historyResponse = await historyReply
    assert.equal(historyResponse.status(), 200)
    const history = await historyResponse.json()
    assert.ok(Array.isArray(history.items) && history.items.some((item) => item.rule_key === probeKey))
    await expect(dialog).not.toContainText(probeKey)
    await expect(dialog).toContainText(PROBE_NAME)
    pass()
    await dialog.getByRole('button', { name: '关闭', exact: true }).click()
    await expect(dialog).toHaveCount(0)

    stage = '已收录站点与人工确认保留'
    const sitesReply = admin.page.waitForResponse((r) => hit(r, 'GET', '/api/v1/catalog/sites'))
    await admin.page.getByRole('tab', { name: '已收录', exact: true }).click()
    const sitesResponse = await sitesReply
    assert.equal(sitesResponse.status(), 200)
    const sites = await sitesResponse.json()
    const site = Array.isArray(sites.items) ? sites.items.find((item) => item.name === SITE_NAME) : null
    assert.ok(site && site.entry_url === SITE_ENTRY)
    const detailReply = admin.page.waitForResponse((r) => hit(r, 'GET', `/api/v1/catalog/sites/${site.id}`))
    await admin.page.getByRole('button', { name: '打开分组', exact: true }).first().click()
    const detailResponse = await detailReply
    assert.equal(detailResponse.status(), 200)
    const detail = await detailResponse.json()
    const group = Array.isArray(detail.groups) ? detail.groups.find((g) => g.name === GROUP_NAME) : null
    assert.ok(
      group &&
        group.category_key === 'codex' &&
        Array.isArray(group.confirmed_tag_keys) &&
        group.confirmed_tag_keys.length === 1 &&
        group.confirmed_tag_keys[0] === TAG_KEY,
    )
    const drawer = admin.page.getByRole('dialog', { name: SITE_NAME, exact: true })
    await expect(drawer).toBeVisible()
    const groupsSection = drawer.locator('section[aria-labelledby="groups-title"]')
    const groupItem = groupsSection.getByRole('listitem').filter({ hasText: GROUP_NAME }).first()
    await expect(groupItem).toContainText('Codex')
    await expect(groupItem).toContainText(TAG_NAME)
    await soft('分组三线复选框', async () => {
      for (const name of ['首模型通过', '超价排除', '尾模型失败']) {
        await expect(groupItem.getByRole('checkbox', { name: `选择 ${name}`, exact: true })).toHaveCount(1)
      }
    })
    await soft('分组三线名称', async () => {
      for (const name of ['首模型通过', '超价排除', '尾模型失败']) {
        await expect(groupItem).toContainText(name)
      }
    })
    pass()

    stage = '分类分析夹具说明'
    await groupItem.getByRole('button', { name: '分类分析（离线夹具）', exact: true }).click()
    const panel = groupItem.getByRole('region', { name: '分类分析' })
    await expect(panel).toBeVisible()
    await expect(panel).toContainText('离线夹具')
    await expect(panel).toContainText('不是实测')
    pass()

    stage = '显式分析实读且证据不足'
    const analyzeButton = panel.locator('button[data-action="analyze"]')
    await expect(analyzeButton).toBeEnabled()
    const analyzeReply = admin.page.waitForResponse((r) =>
      hit(r, 'POST', `/api/v1/catalog/groups/${group.id}/taxonomy/analyses`),
    )
    await analyzeButton.click()
    const analyzeResponse = await analyzeReply
    assert.equal(analyzeResponse.status(), 200)
    const analyzeHeaders = await analyzeResponse.request().allHeaders()
    assert.equal(Object.keys(analyzeHeaders).filter((k) => k.toLowerCase() === 'idempotency-key').length, 1)
    const analyzeSent = analyzeResponse.request().postDataJSON()
    assert.deepEqual(Object.keys(analyzeSent).sort(), ['expected_group_version', 'expected_policy_version'])
    assert.equal(analyzeSent.expected_group_version, group.version)
    assert.equal(analyzeSent.expected_policy_version, after.policy.version)
    const analyzed = await analyzeResponse.json()
    assert.ok(validAnalyze(analyzed))
    assert.equal(analyzed.provider, 'deterministic_fixture')
    assert.equal(analyzed.measured, false)
    assert.equal(analyzed.response.group_id, group.id)
    assert.equal(analyzed.response.group_version, group.version)
    assert.equal(analyzed.response.policy_version, after.policy.version)
    assert.ok(analyzed.response.decisions.some((d) => d.kind === 'tag' && d.key === TAG_KEY))
    assert.ok(analyzed.response.decisions.some((d) => d.kind === 'tag' && d.key === probeKey))
    assert.ok(allInsufficient(analyzed.response))
    await expect(panel).toContainText('证据不足')
    await expect(panel).not.toContainText('建议匹配')
    await expect(panel).not.toContainText('置信度')
    pass()

    stage = '只读预览页面点击且无实测'
    const previewButton = groupItem.getByRole('button', { name: `预览分类变量：${GROUP_NAME}`, exact: true })
    await expect(previewButton).toBeVisible()
    await expect(previewButton).toHaveAttribute('aria-expanded', 'false')
    assert.equal(previewGets, 0)
    const analysisPostsBefore = analysisPosts
    const previewReply = admin.page.waitForResponse((r) =>
      hit(r, 'GET', `/api/v1/catalog/groups/${group.id}/taxonomy/preview`),
    )
    await previewButton.click()
    const previewResponse = await previewReply
    assert.equal(previewResponse.status(), 200)
    assert.equal(new URL(previewResponse.url()).origin, origin)
    const preview = await previewResponse.json()
    assert.ok(validPreview(preview))
    assert.equal(preview.preview.data.group_id, group.id)
    assert.equal(preview.preview.data.group_version, group.version)
    assert.equal(preview.preview.data.confirmed_category_key, 'codex')
    assert.ok(preview.preview.data.confirmed_tag_keys.includes(TAG_KEY))
    assert.equal(preview.preview.data.policy.version, after.policy.version)
    assert.ok(preview.preview.data.policy.rules.some((r) => r.kind === 'tag' && r.key === probeKey))
    assert.equal(previewGets, 1)
    assert.equal(analysisPosts, analysisPostsBefore)
    const previewPanel = groupItem.getByRole('region', { name: '分类变量预览' })
    await expect(previewPanel).toBeVisible()
    await expect(previewPanel).toContainText(`分组版本 v${group.version}`)
    await expect(previewPanel).toContainText(`政策 v${after.policy.version}`)
    await expect(previewPanel).toContainText(TAG_KEY)
    await expect(previewPanel).toContainText('仅预览、不是实测')
    await expect(previewPanel).not.toContainText('context_digest')
    await expect(previewButton).toHaveAttribute('aria-expanded', 'true')
    pass()

    stage = '只读预览收起'
    await previewButton.click()
    await expect(previewPanel).toHaveCount(0)
    await expect(previewButton).toHaveAttribute('aria-expanded', 'false')
    assert.equal(previewGets, 1)
    assert.equal(analysisPosts, analysisPostsBefore)
    pass()

    stage = '关闭站点抽屉'
    await admin.page.keyboard.press('Escape')
    await expect(drawer).toHaveCount(0)
    pass()

    stage = '管理员收藏取消与重新收藏'
    const favoritesReply = admin.page.waitForResponse((r) => hit(r, 'GET', '/api/v1/catalog/favorites'))
    await admin.page.getByRole('button', { name: '我的收藏', exact: true }).click()
    const favoritesResponse = await favoritesReply
    assert.equal(favoritesResponse.status(), 200)
    const favorites = await favoritesResponse.json()
    assert.ok(validFavoritePage(favorites))
    assert.ok(favorites.items.some((item) => item.site_id === site.id && item.name === SITE_NAME))
    const favDialog = admin.page.getByRole('dialog', { name: '我的收藏', exact: true })
    await expect(favDialog).toBeVisible()
    await expect(favDialog).toContainText(SITE_NAME)
    const removeReply = admin.page.waitForResponse((r) =>
      hit(r, 'DELETE', `/api/v1/catalog/sites/${site.id}/favorite`),
    )
    await favDialog.getByRole('button', { name: `取消收藏站点 ${SITE_NAME}`, exact: true }).click()
    const removeResponse = await removeReply
    assert.equal(removeResponse.status(), 204)
    assert.equal(new URL(removeResponse.url()).origin, origin)
    assert.equal(removeResponse.request().postData(), null)
    const afterRemove = await read(admin.context, '/api/v1/catalog/favorites')
    assert.ok(!afterRemove.items.some((item) => item.site_id === site.id))
    const addReply = admin.page.waitForResponse((r) => hit(r, 'PUT', `/api/v1/catalog/sites/${site.id}/favorite`))
    await favDialog.getByRole('button', { name: `收藏站点 ${SITE_NAME}`, exact: true }).click()
    const addResponse = await addReply
    assert.equal(addResponse.status(), 204)
    assert.equal(new URL(addResponse.url()).origin, origin)
    assert.equal(addResponse.request().postData(), null)
    const afterAdd = await read(admin.context, '/api/v1/catalog/favorites')
    assert.ok(afterAdd.items.some((item) => item.site_id === site.id))
    pass()
    await favDialog.getByRole('button', { name: '关闭', exact: true }).click()
    await expect(favDialog).toHaveCount(0)

    stage = '低倍率对比夹具组（需 m2-seed catalog-rank-fixture）'
    const detailAgainReply = admin.page.waitForResponse((r) => hit(r, 'GET', `/api/v1/catalog/sites/${site.id}`))
    await admin.page.getByRole('button', { name: '打开分组', exact: true }).first().click()
    const detailAgainResponse = await detailAgainReply
    assert.equal(detailAgainResponse.status(), 200)
    const detailAgain = await detailAgainResponse.json()
    const cheap = Array.isArray(detailAgain.groups)
      ? detailAgain.groups.find((g) => g.name === CHEAP_GROUP)
      : null
    const stale = Array.isArray(detailAgain.groups)
      ? detailAgain.groups.find((g) => g.name === STALE_GROUP)
      : null
    const baseGroup = Array.isArray(detailAgain.groups)
      ? detailAgain.groups.find((g) => g.name === GROUP_NAME)
      : null
    assert.ok(cheap && stale && baseGroup)
    const cheapLine = Array.isArray(cheap.lines) ? cheap.lines.find((l) => l.model_key === PASS_MODEL) : null
    const staleLine = Array.isArray(stale.lines) ? stale.lines.find((l) => l.model_key === PASS_MODEL) : null
    const baseLine = Array.isArray(baseGroup.lines) ? baseGroup.lines.find((l) => l.model_key === PASS_MODEL) : null
    assert.ok(
      cheapLine &&
        cheapLine.quote.state === 'comparable' &&
        cheapLine.quote.currency === 'CNY' &&
        cheapLine.quote.billing_unit === 'token_reference' &&
        sameDecimal(cheapLine.quote.effective_multiplier, CHEAP_MULTIPLIER),
    )
    assert.ok(
      baseLine &&
        baseLine.quote.state === 'comparable' &&
        baseLine.quote.currency === 'CNY' &&
        baseLine.quote.billing_unit === 'token_reference' &&
        sameDecimal(baseLine.quote.effective_multiplier, BASE_MULTIPLIER),
    )
    assert.ok(
      staleLine &&
        staleLine.quote.state === 'stale' &&
        sameDecimal(staleLine.quote.nominal_multiplier, STALE_MULTIPLIER) &&
        staleLine.quote.effective_multiplier === null,
    )
    const drawerAgain = admin.page.getByRole('dialog', { name: SITE_NAME, exact: true })
    await expect(drawerAgain).toBeVisible()
    const lowRate = drawerAgain.locator('section[aria-labelledby="low-rate-title"]')
    await expect(lowRate).toContainText('同模型低倍率对比')
    await expect(lowRate).toContainText(PASS_MODEL)
    await expect(lowRate).toContainText('CNY · token_reference')
    await expect(lowRate.locator('ol')).toHaveCount(1)
    const entries = lowRate.locator('ol li')
    await expect(entries).toHaveCount(2)
    await expect(entries.nth(0)).toContainText(CHEAP_GROUP)
    await expect(entries.nth(0)).toContainText('最低')
    await expect(entries.nth(1)).toContainText(GROUP_NAME)
    const firstText = await entries.nth(0).innerText()
    const secondText = await entries.nth(1).innerText()
    assert.ok(sameDecimal(multiplierOf(firstText), CHEAP_MULTIPLIER))
    assert.ok(sameDecimal(multiplierOf(secondText), BASE_MULTIPLIER))
    await expect(lowRate).not.toContainText(STALE_GROUP)
    assert.ok(!/0\.05/.test(await lowRate.innerText()))
    await expect(lowRate).toContainText('暂不提供稳定性排行')
    await expect(lowRate.getByRole('heading', { name: /稳定性排行/ })).toHaveCount(0)
    pass()

    stage = '读者独立上下文'
    const reader = await open()
    await login(reader.page, 'm2_reader')
    await reader.page.getByRole('button', { name: '渠道与分组', exact: true }).click()
    await expect(reader.page.getByRole('tab', { name: '模型', exact: true })).toBeVisible()
    const readerFavoritesReply = reader.page.waitForResponse((r) => hit(r, 'GET', '/api/v1/catalog/favorites'))
    await reader.page.getByRole('button', { name: '我的收藏', exact: true }).click()
    const readerFavoritesResponse = await readerFavoritesReply
    assert.equal(readerFavoritesResponse.status(), 200)
    const readerFavorites = await readerFavoritesResponse.json()
    assert.ok(validFavoritePage(readerFavorites))
    assert.equal(readerFavorites.items.length, 0)
    const readerDialog = reader.page.getByRole('dialog', { name: '我的收藏', exact: true })
    await expect(readerDialog).toBeVisible()
    await expect(readerDialog).toContainText('还没有收藏')
    await expect(readerDialog).not.toContainText(SITE_NAME)
    pass()

    stage = '读者没有管理标签写入口'
    await expect(reader.page.getByRole('button', { name: '标签规则', exact: true })).toHaveCount(0)
    await expect(reader.page.getByRole('button', { name: '标签管理', exact: true })).toHaveCount(0)
    pass()

    stage = '读者站点详情只读摘要'
    await readerDialog.getByRole('button', { name: '关闭', exact: true }).click()
    await expect(readerDialog).toHaveCount(0)
    const readerSitesReply = reader.page.waitForResponse((r) => hit(r, 'GET', '/api/v1/catalog/sites'))
    await reader.page.getByRole('tab', { name: '已收录', exact: true }).click()
    const readerSitesResponse = await readerSitesReply
    assert.equal(readerSitesResponse.status(), 200)
    const readerSites = await readerSitesResponse.json()
    const readerSite = Array.isArray(readerSites.items) ? readerSites.items.find((item) => item.name === SITE_NAME) : null
    assert.ok(readerSite && readerSite.entry_url === SITE_ENTRY)
    const readerDetailReply = reader.page.waitForResponse((r) => hit(r, 'GET', `/api/v1/catalog/sites/${readerSite.id}`))
    await reader.page.getByRole('button', { name: '打开分组', exact: true }).first().click()
    assert.equal((await readerDetailReply).status(), 200)
    const readerDrawer = reader.page.getByRole('dialog', { name: SITE_NAME, exact: true })
    await expect(readerDrawer).toBeVisible()
    const readerGroups = readerDrawer.locator('section[aria-labelledby="groups-title"]')
    const readerGroup = readerGroups.getByRole('listitem').filter({ hasText: GROUP_NAME }).first()
    await expect(readerGroup).toContainText('Codex')
    await expect(readerGroup).toContainText(TAG_NAME)
    await expect(readerGroup.getByRole('button', { name: '确认 / 修订分类', exact: true })).toHaveCount(0)
    await expect(readerGroup.getByRole('button', { name: '分类分析（离线夹具）', exact: true })).toHaveCount(0)
    await expect(readerGroup.getByRole('button', { name: `预览分类变量：${GROUP_NAME}`, exact: true })).toHaveCount(0)
    pass()

    stage = '无原生弹窗、无脚本错误、无外部请求、API 同源'
    assert.equal(dialogs, 0)
    assert.equal(jsErrors, 0)
    assert.equal(external, 0)
    assert.equal(origins.size, 1)
    assert.ok(origins.has(origin))
    pass()
    console.log(`分类路径通过：${passed} 项`)
  } catch {
    console.error(`隔离分类路径失败阶段：${stage}；已通过 ${passed} 项，停止且不重跑`)
    process.exitCode = 1
  } finally {
    clearTimeout(guard)
    for (const context of contexts) await context.close().catch(() => {})
    await browser?.close().catch(() => {})
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) await main()
