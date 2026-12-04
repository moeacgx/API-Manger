// 只测纯合同逻辑：全部为合成值，不启动浏览器、数据库、服务或网络。
import test from 'node:test'
import assert from 'node:assert/strict'
import {
  readEnv,
  decimalText,
  sameDecimal,
  exactKeys,
  validRule,
  validTaxonomy,
  validFavoritePage,
  validDecision,
  validAnalyze,
  validPreview,
  allInsufficient,
} from './m2-catalog-taxonomy-path.mjs'

const baseEnv = {
  M2_ISOLATED_FIXTURE: '1',
  M2_FIXTURE_PASSWORD: 'synthetic-value',
  M2_CATALOG_TAXONOMY_ORIGIN: 'http://127.0.0.1:8080',
}

test('隔离入口与合成凭据精确，默认拒绝', () => {
  assert.deepEqual(readEnv(baseEnv), { origin: 'http://127.0.0.1:8080', secret: 'synthetic-value' })
  for (const patch of [
    { M2_ISOLATED_FIXTURE: '0' },
    { M2_ISOLATED_FIXTURE: undefined },
    { M2_FIXTURE_PASSWORD: '' },
    { M2_FIXTURE_PASSWORD: undefined },
    { M2_CATALOG_TAXONOMY_ORIGIN: undefined },
    { M2_CATALOG_TAXONOMY_ORIGIN: 'https://127.0.0.1:8080' },
    { M2_CATALOG_TAXONOMY_ORIGIN: 'http://localhost:8080' },
    { M2_CATALOG_TAXONOMY_ORIGIN: 'http://127.0.0.1' },
    { M2_CATALOG_TAXONOMY_ORIGIN: 'http://127.0.0.1:8080/' },
    { M2_CATALOG_TAXONOMY_ORIGIN: 'http://127.0.0.1:8080/api' },
    { M2_CATALOG_TAXONOMY_ORIGIN: 'http://127.0.0.1:8080?x=1' },
    { M2_CATALOG_TAXONOMY_ORIGIN: 'http://user@127.0.0.1:8080' },
  ]) {
    assert.equal(readEnv({ ...baseEnv, ...patch }), null)
  }
})

test('十进制等价只做字符串规范化', () => {
  assert.equal(decimalText('0.10'), '0.1')
  assert.equal(decimalText('0.20'), '0.2')
  assert.equal(decimalText('4.00'), '4')
  assert.equal(decimalText('004.500'), '4.5')
  assert.equal(decimalText('-0.00'), '0')
  assert.equal(decimalText('-2.50'), '-2.5')
  assert.ok(sameDecimal('0.1', '0.10'))
  assert.ok(sameDecimal('0.20', '0.2'))
  assert.ok(!sameDecimal('0.05', '0.5'))
  assert.ok(!sameDecimal(null, '0.1'))
  for (const bad of ['', '1e3', 'NaN', '0.1.2', null, 1, undefined]) {
    assert.throws(() => decimalText(bad), /断言未通过/)
  }
})

const configuration = {
  name: '隔离标签',
  description: '',
  match_prompt: '',
  exclude_prompt: '',
  positive_examples: [],
  negative_examples: [],
  active: true,
}
const rule = { kind: 'tag', key: 'm2_fixture', category_key: 'codex', version: 2, configuration }
const overview = {
  policy: { version: 5, template: '公共模板', rules: [rule] },
  public_variables: ['group_name'],
  own_variable: '每项规则仅可引用自己的稳定键',
  provider: 'deterministic_fixture',
  schema: 'catalog.taxonomy.v1',
}

test('分类政策与规则形状精确', () => {
  assert.ok(exactKeys(rule, ['kind', 'key', 'category_key', 'version', 'configuration']))
  assert.ok(validRule(rule))
  assert.ok(!validRule({ ...rule, extra: 1 }))
  assert.ok(!validRule({ ...rule, configuration: { ...configuration, extra: 1 } }))
  assert.ok(!validRule({ ...rule, version: 0 }))
  assert.ok(validTaxonomy(overview))
  assert.ok(!validTaxonomy({ ...overview, provider: 'other' }))
  assert.ok(!validTaxonomy({ ...overview, policy: { ...overview.policy, rules: [{ ...rule, extra: 1 }] } }))
  assert.ok(!validTaxonomy({ ...overview, public_variables: undefined }))
})

const favorite = {
  site_id: 's1',
  name: '隔离验收站',
  entry_url: 'https://m2-fixture.example.test',
  collected: true,
  created_at: '2026-12-01T00:00:00Z',
}

test('收藏分页形状精确', () => {
  assert.ok(validFavoritePage({ items: [favorite], next_after: null, limit: 50 }))
  assert.ok(!validFavoritePage({ items: [{ ...favorite, actor_id: 1 }], next_after: null, limit: 50 }))
  assert.ok(!validFavoritePage({ items: [favorite], next_after: 3, limit: 50 }))
  assert.ok(!validFavoritePage({ items: [favorite], next_after: null }))
})

const decision = {
  kind: 'tag',
  key: 'm2_fixture',
  rule_version: 2,
  verdict: 'insufficient',
  confidence: 0,
  reason: '确定性假提供者未执行真实分类或质量检测',
  evidence_keys: [],
}
const analyze = {
  outcome: 'recorded',
  request_id: 'analysis-1',
  provider: 'deterministic_fixture',
  measured: false,
  response: {
    context_digest: 'd',
    schema: 'catalog.taxonomy.v1',
    site_id: 's1',
    group_id: 'g1',
    group_version: 2,
    policy_version: 5,
    decisions: [decision],
  },
  receipt: { id: 'a1', expires_at: '2026-12-04T00:15:00Z' },
}

test('显式分析形状与证据不足不显示通过', () => {
  assert.ok(validDecision(decision))
  assert.ok(!validDecision({ ...decision, confidence: 101 }))
  assert.ok(!validDecision({ ...decision, verdict: 'passed' }))
  assert.ok(validAnalyze(analyze))
  assert.ok(!validAnalyze({ ...analyze, measured: true }))
  assert.ok(!validAnalyze({ ...analyze, response: { ...analyze.response, extra: 1 } }))
  assert.ok(allInsufficient(analyze.response))
  assert.ok(!allInsufficient({ decisions: [{ ...decision, verdict: 'match', confidence: 90 }] }))
  assert.ok(!allInsufficient({ decisions: [] }))
})

const preview = {
  preview: {
    context_digest: 'd',
    contract: 'c',
    instructions: [],
    data: {
      schema: 'catalog.taxonomy.v1',
      site_id: 's1',
      site_version: 1,
      group_id: 'g1',
      group_version: 2,
      group_name: '同一上游分组',
      group_description: '',
      confirmed_category_key: 'codex',
      confirmed_tag_keys: ['m2_fixture'],
      models: [],
      external_evidence_ids: [],
      evidence: [],
      policy: { version: 5, template: '公共模板', rules: [rule] },
    },
    issued_at: '2026-12-04T00:00:00Z',
    expires_at: '2026-12-04T00:15:00Z',
  },
  provider: 'deterministic_fixture',
  measured: false,
}

test('只读预览形状与无实测', () => {
  assert.ok(validPreview(preview))
  assert.ok(!validPreview({ ...preview, measured: true }))
  assert.ok(
    !validPreview({
      ...preview,
      preview: { ...preview.preview, data: { ...preview.preview.data, confirmed_category_key: 1 } },
    }),
  )
})
