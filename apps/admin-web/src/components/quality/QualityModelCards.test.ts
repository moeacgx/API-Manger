import { flushPromises, mount, type DOMWrapper } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'
import type {
  CheckEvidence,
  CheckKind,
  EvidenceSample,
  Outcome,
  Source,
  VisibleEvidenceItem,
} from '@/api/quality'
import QualityModelCards from '@/components/quality/QualityModelCards.vue'
import { DEFAULT_CARD_METRICS, buildModelCards } from '@/lib/quality-card'

// 模型卡片渲染：渠道/分组与模型固定可见；同一模型在不同渠道/分组各自一张；
// 缺失与 0 分开；版本混合不合并；查看/编辑渠道只发出渠道 ID 与意图。

function sample(partial: Partial<EvidenceSample> = {}): EvidenceSample {
  return {
    sample_id: 'sample-1',
    started_at_ms: 1,
    ended_at_ms: 2,
    latency_ms: 120,
    request_attempted: true,
    request_started_at_ms: 1,
    request_ended_at_ms: 2,
    outcome: 'passed',
    reason: 'measured',
    http_status: 200,
    response_sha256: null,
    cached_tokens: null,
    prompt_tokens: 12,
    score: null,
    ...partial,
  }
}

function check(kind: CheckKind, partial: Partial<CheckEvidence> = {}): CheckEvidence {
  return {
    kind,
    check_version: '1',
    sample_bank_version: 'bank-v1',
    required: true,
    outcome: 'passed',
    reason: 'measured',
    samples: [],
    statistics: {
      attempted: 0,
      successful: 0,
      cache_fields_present: 0,
      cache_hits: 0,
      minimum_latency_ms: null,
      maximum_latency_ms: null,
      observation_ms: 0,
    },
    ...partial,
  }
}

interface ItemOptions {
  id?: number
  lineId?: string
  groupId?: string
  requestModel?: string
  source?: Source
  round?: number
  recordedAt?: string
  checks?: CheckEvidence[]
  catalog?: unknown
  outcome?: Outcome
  preview?: unknown
}

function item(options: ItemOptions = {}): VisibleEvidenceItem {
  const lineId = options.lineId ?? 'l1'
  const groupId = options.groupId ?? 'g1'
  const requestModel = options.requestModel ?? 'GPT X'
  const source = options.source ?? 'authorized_trial'
  const round = options.round ?? 1
  const binding = {
    line_id: lineId,
    group_id: groupId,
    request_model: requestModel,
    expected_model: `${requestModel}-2026`,
    mapping_version: 'm1',
  }
  const evidence = {
    binding,
    source,
    executor_version: 'exec-1',
    plan_key: 'p1',
    plan_version: '2',
    round,
    started_at_ms: 1,
    ended_at_ms: 2,
    duration_ms: 1,
    maximum_duration_ms: 10000,
    outcome: options.outcome ?? 'passed',
    checks: options.checks ?? [],
    requests_used: 1,
    qualifies_for_intake: false as const,
    ...(options.preview !== undefined ? { drawing_preview: options.preview } : {}),
  }
  const base = {
    id: options.id ?? 1,
    job_id: 'job-1',
    line_id: lineId,
    round,
    recorded_at: options.recordedAt ?? '2026-12-01T10:00:00Z',
    source,
    outcome: options.outcome ?? 'passed',
    snapshot: {
      binding,
      source,
      registration_version: 3,
      expires_at: '2026-12-31T00:00:00Z',
    },
    evidence,
  }
  return (options.catalog !== undefined ? { ...base, catalog: options.catalog } : base) as unknown as VisibleEvidenceItem
}

function catalog(siteId = 's1', groupId = 'g1') {
  return {
    site_id: siteId,
    site_name: `站点 ${siteId}`,
    group_id: groupId,
    group_name: `分组 ${groupId}`,
  }
}

function mountCards(items: VisibleEvidenceItem[], checks: CheckKind[], canEditChannel = false) {
  const cards = buildModelCards(items, checks)
  const wrapper = mount(QualityModelCards, {
    props: {
      cards,
      checks,
      metrics: [...DEFAULT_CARD_METRICS],
      canEditChannel,
    },
  })
  mountedCards.push(wrapper)
  return wrapper
}

const mountedCards: ReturnType<typeof mount>[] = []

afterEach(() => {
  for (const wrapper of mountedCards.splice(0)) wrapper.unmount()
  document.body.innerHTML = ''
})

/** 打开某个测项的帮助浮层并返回其文字：分母、缺值原因与版本明细都按需读取。 */
async function readHelp(row: Pick<DOMWrapper<Element>, 'get'>): Promise<string> {
  await row.get('button[aria-haspopup="dialog"]').trigger('click')
  await new Promise((resolve) => setTimeout(resolve, 0))
  return document.body.textContent ?? ''
}

describe('模型卡片列表', () => {
  it('同一模型在不同渠道/分组各自一张卡；定位信息与来源固定可见', async () => {
    const wrapper = mountCards(
      [
        item({ id: 1, catalog: catalog('s1', 'g1'), checks: [check('candy')] }),
        item({
          id: 2,
          lineId: 'l2',
          groupId: 'g2',
          catalog: catalog('s1', 'g2'),
          checks: [check('candy')],
        }),
      ],
      ['candy'],
    )

    const cards = wrapper.findAll('[data-testid="model-card"]')
    expect(cards).toHaveLength(2)
    const g2 = cards.find((card) => card.text().includes('分组 g2'))!
    expect(g2.text()).toContain('站点 s1')
    expect(g2.text()).toContain('GPT X')
    expect(g2.text()).toContain('正式授权实测')
    expect(g2.text()).toContain('1 轮')
    // 内部标识默认不在卡头，收进「标识详情」帮助。
    expect(g2.text()).not.toContain('l2')
    expect(g2.text()).not.toContain('映射')
    expect(g2.text()).not.toContain('GPT X-2026')
    await g2.get('button[aria-label="标识详情：说明"]').trigger('click')
    await new Promise((resolve) => setTimeout(resolve, 0))
    const ids = document.body.textContent ?? ''
    expect(ids).toContain('l2')
    expect(ids).toContain('g2')
    expect(ids).toContain('m1')
    expect(ids).toContain('GPT X-2026')
  })

  it('点击“查看渠道分组”/“编辑渠道”只发出渠道 ID 与意图，编辑按钮仅管理员可见', async () => {
    const widget = mountCards([item({ catalog: catalog('s1', 'g1'), checks: [check('candy')] })], ['candy'])
    expect(widget.find('[data-testid="open-channel-edit"]').exists()).toBe(false)
    await widget.get('[data-testid="open-channel-groups"]').trigger('click')
    expect(widget.emitted('open-channel')?.at(-1)).toEqual([{ siteId: 's1', intent: 'groups' }])

    const admin = mountCards(
      [item({ catalog: catalog('s1', 'g1'), checks: [check('candy')] })],
      ['candy'],
      true,
    )
    await admin.get('[data-testid="open-channel-edit"]').trigger('click')
    expect(admin.emitted('open-channel')?.at(-1)).toEqual([{ siteId: 's1', intent: 'edit' }])
  })

  it('没有渠道投影时显示未关联与已知分组键，不按名称猜身份', () => {
    const wrapper = mountCards([item({ checks: [check('candy')] })], ['candy'])
    const text = wrapper.get('[data-testid="model-card"]').text()
    expect(text).toContain('未关联渠道')
    // 空值提示只出现一次；已知分组键在标识详情里。
    expect(text.match(/未关联/g)).toHaveLength(1)
    expect(text).not.toContain('g1')
    expect(wrapper.find('[data-testid="open-channel-groups"]').exists()).toBe(false)
  })

  it('测项值按各自样本显示：缓存命中/字段、糖果答对/已评估、Veridrop 的 0 分保留', async () => {
    const wrapper = mountCards(
      [
        item({
          checks: [
            check('cache_stability', {
              statistics: {
                attempted: 3,
                successful: 3,
                cache_fields_present: 3,
                cache_hits: 0,
                minimum_latency_ms: 1,
                maximum_latency_ms: 2,
                observation_ms: 10,
              },
            }),
            check('candy', {
              samples: [sample({ score: 0 }), sample({ sample_id: 'sample-2', score: 100 })],
            }),
            check('veridrop', {
              outcome: 'insufficient_evidence',
              samples: [sample({ sample_id: 'v-1', score: 0 })],
            }),
            check('image_generation'),
          ],
        }),
      ],
      ['cache_stability', 'candy', 'veridrop', 'availability'],
    )

    const card = wrapper.get('[data-testid="model-card"]')
    // 默认只露短标签和数值；分母与说明不常驻。
    const cache = card.get('[data-check="cache_stability"]')
    expect(cache.text()).toContain('缓存')
    expect(cache.text()).toContain('0/3')
    expect(cache.text()).not.toContain('命中 / 有字段样本')
    expect(card.get('[data-check="candy"]').text()).toContain('1/2')
    expect(card.get('[data-check="candy"]').text()).not.toContain('答对')
    expect(card.get('[data-check="veridrop"]').text()).toMatch(/Veridrop\s*0/)
    // 帮助里按需读取分母含义；图标按钮带测项+结果名称，不只靠颜色。
    expect(cache.get('button[aria-haspopup="dialog"]').attributes('aria-label')).toContain('缓存稳定性')
    expect(await readHelp(cache)).toContain('命中 / 有字段样本')
    expect(await readHelp(card.get('[data-check="candy"]'))).toContain('答对 / 已评估样本')
    expect(await readHelp(card.get('[data-check="veridrop"]'))).toContain('0–100 样本分数')
    // 未出现的测项显示 —，原因按需读。
    const availability = card.get('[data-check="availability"]')
    expect(availability.text()).toContain('—')
    expect(await readHelp(availability)).toContain('无已加载证据')
    // 生图不在列里。
    expect(card.find('[data-check="image_generation"]').exists()).toBe(false)
  })

  it('缓存字段未知时显示 — 并说明不计未命中，不把 0 当命中率', async () => {
    const wrapper = mountCards(
      [
        item({
          checks: [
            check('cache_stability', {
              outcome: 'failed',
              reason: 'cache_fields_unknown',
              statistics: {
                attempted: 2,
                successful: 2,
                cache_fields_present: 0,
                cache_hits: 0,
                minimum_latency_ms: 1,
                maximum_latency_ms: 2,
                observation_ms: 10,
              },
            }),
          ],
        }),
      ],
      ['cache_stability'],
    )
    const row = wrapper.get('[data-check="cache_stability"]')
    expect(row.text()).toContain('—')
    expect(row.text()).not.toContain('0/')
    expect(row.get('button[aria-haspopup="dialog"]').attributes('aria-label')).toContain('未通过')
    expect(await readHelp(row)).toContain('缓存字段未知，不计为未命中')
  })

  it('版本混合时短提示“版本不一致”，各版本轮次按需读，不显示合并比率', async () => {
    const wrapper = mountCards(
      [
        item({ id: 1, checks: [check('candy', { check_version: '1' })] }),
        item({
          id: 2,
          round: 2,
          recordedAt: '2026-12-02T10:00:00Z',
          checks: [check('candy', { check_version: '2' })],
        }),
      ],
      ['candy'],
    )
    const row = wrapper.get('[data-check="candy"]')
    expect(row.text()).toContain('版本不一致')
    expect(row.text()).not.toContain('%')
    const help = await readHelp(row)
    expect(help).toContain('未合并')
    expect(help).toContain('v1 × 1')
    expect(help).toContain('v2 × 1')
  })

  it('HTML 绘画行显示状态条与样本状态；没有预览时明确说明', () => {
    const wrapper = mountCards(
      [
        item({
          round: 2,
          checks: [
            check('html_drawing', {
              outcome: 'insufficient_evidence',
              reason: 'manual_review_required',
              samples: [
                sample({ sample_id: 'HtmlDrawing-1', outcome: 'insufficient_evidence' }),
              ],
            }),
          ],
        }),
      ],
      ['html_drawing'],
    )
    const row = wrapper.get('[data-check="html_drawing"]')
    expect(row.find('[data-testid="drawing-status"]').exists()).toBe(true)
    expect(row.text()).toContain('第 2 轮')
    expect(row.text()).toContain('待复核 1')
    expect(row.text()).toContain('当前证据没有静态预览')
  })

  it('绘画卡默认只露状态条；有有效引用时悬停才在浮层里出现同源 PNG', async () => {
    const wrapper = mountCards(
      [
        item({
          round: 2,
          checks: [
            check('html_drawing', {
              outcome: 'insufficient_evidence',
              reason: 'manual_review_required',
              samples: [sample({ sample_id: 'HtmlDrawing-1', outcome: 'insufficient_evidence' })],
            }),
          ],
          preview: { round: 2, sample_id: 'HtmlDrawing-1' },
        }),
      ],
      ['html_drawing'],
    )
    expect(document.body.querySelector('img')).toBeNull()
    expect(wrapper.text()).not.toContain('没有静态预览')
    const toggle = wrapper.get('[data-testid="drawing-status-toggle"]')
    toggle.element.dispatchEvent(new PointerEvent('pointerenter', { pointerType: 'mouse' }))
    await new Promise((resolve) => setTimeout(resolve, 0))
    expect(document.body.querySelector('img')?.getAttribute('src')).toBe(
      '/api/v1/quality/jobs/job-1/drawing-preview?round=2&sample_id=HtmlDrawing-1',
    )
    toggle.element.dispatchEvent(new PointerEvent('pointerleave', { pointerType: 'mouse' }))
    await new Promise((resolve) => setTimeout(resolve, 160))
    expect(document.body.querySelector('img')).toBeNull()
  })

  it('夹具与模拟来源在卡片上明确标注非实测', () => {
    const wrapper = mountCards(
      [
        item({ id: 1, source: 'protocol_fixture', checks: [check('candy')] }),
        item({ id: 2, lineId: 'l2', source: 'simulation', checks: [check('candy')] }),
      ],
      ['candy'],
    )
    const texts = wrapper.findAll('[data-testid="model-card"]').map((card) => card.text())
    expect(texts.some((text) => text.includes('协议夹具 · 非实测'))).toBe(true)
    expect(texts.some((text) => text.includes('模拟 · 非正式'))).toBe(true)
  })

  it('列表为空时说明当前勾选的测项没有可展示结果', async () => {
    const wrapper = mount(QualityModelCards, {
      props: { cards: [], checks: ['candy'], metrics: [...DEFAULT_CARD_METRICS], canEditChannel: false },
    })
    await flushPromises()
    expect(wrapper.get('[data-testid="model-cards-empty"]').text()).toContain('没有可展示的结果')
  })
})
