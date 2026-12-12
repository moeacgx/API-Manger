import { describe, expect, it } from 'vitest'
import type {
  CheckEvidence,
  CheckKind,
  EvidenceItem,
  EvidenceSample,
  Outcome,
  Source,
  VisibleEvidenceItem,
} from '@/api/quality'
import {
  DEFAULT_CARD_CHECKS,
  DEFAULT_CARD_METRICS,
  DEFAULT_CARD_PREFERENCES,
  buildModelCards,
  cardMetricValue,
  cardPreferencesKey,
  drawingPreviewUrl,
  parseCardPreferences,
  projectEvidenceSites,
  readCardPreferences,
  readDrawingPreview,
  readEvidenceCatalog,
  writeCardPreferences,
  type PreferenceStorage,
} from '@/lib/quality-card'

// 卡片口径回归：一张卡只代表精确来源 + 线路 + 分组 + 请求模型 + 映射版本；
// 隐藏记录不参与；缺失与 0 区分；版本混合不产出一个合并比率；
// Veridrop 只认 0..100 样本分数；绘画预览只接受严格一致的引用。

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
  jobId?: string
  lineId?: string
  groupId?: string
  requestModel?: string
  expectedModel?: string
  mappingVersion?: string
  source?: Source
  round?: number
  recordedAt?: string
  checks?: CheckEvidence[]
  catalog?: unknown
  outcome?: Outcome
  /** 证据级未知字段；null 表示显式给出 null。 */
  preview?: unknown
  /** 条目级未知字段，仅在 preview 未给时使用。 */
  itemPreview?: unknown
}

function item(options: ItemOptions = {}): VisibleEvidenceItem {
  const lineId = options.lineId ?? 'l1'
  const groupId = options.groupId ?? 'g1'
  const requestModel = options.requestModel ?? 'GPT X'
  const expectedModel = options.expectedModel ?? `${requestModel}-2026`
  const mappingVersion = options.mappingVersion ?? 'm1'
  const source = options.source ?? 'authorized_trial'
  const round = options.round ?? 1
  const binding = {
    line_id: lineId,
    group_id: groupId,
    request_model: requestModel,
    expected_model: expectedModel,
    mapping_version: mappingVersion,
  }
  const baseEvidence = {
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
  }
  const evidence =
    options.preview !== undefined
      ? { ...baseEvidence, drawing_preview: options.preview }
      : baseEvidence
  const base = {
    id: options.id ?? 1,
    job_id: options.jobId ?? 'job-1',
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
  const withCatalog =
    options.catalog !== undefined ? { ...base, catalog: options.catalog } : base
  const withItemPreview =
    options.preview === undefined && options.itemPreview !== undefined
      ? { ...withCatalog, drawing_preview: options.itemPreview }
      : withCatalog
  return withItemPreview as unknown as VisibleEvidenceItem
}

function hiddenItem(): EvidenceItem {
  return {
    id: 99,
    job_id: 'hidden',
    line_id: 'l-hidden',
    round: 1,
    recorded_at: '2026-12-01T10:00:00Z',
    source: null,
    outcome: 'insufficient_evidence',
    snapshot: null,
    evidence: null,
  }
}

function catalog(siteId = 's1', groupId = 'g1') {
  return {
    site_id: siteId,
    site_name: `站点 ${siteId}`,
    group_id: groupId,
    group_name: `分组 ${groupId}`,
  }
}

describe('渠道/分组投影', () => {
  it('只有可展示证据上的严格 catalog 才能核对出渠道', () => {
    const valid = item({ catalog: catalog() })
    expect(readEvidenceCatalog(valid)).toEqual({
      siteId: 's1',
      siteName: '站点 s1',
      groupId: 'g1',
      groupName: '分组 g1',
    })

    expect(readEvidenceCatalog(hiddenItem())).toBeNull()
    expect(readEvidenceCatalog(item())).toBeNull()
    // group_id 与快照不一致：不按名称猜身份。
    expect(readEvidenceCatalog(item({ catalog: catalog('s1', 'g2') }))).toBeNull()
    // 多出未知键或名称缺失都判无效。
    expect(
      readEvidenceCatalog(item({ catalog: { ...catalog(), extra: 'x' } })),
    ).toBeNull()
    expect(
      readEvidenceCatalog(item({ catalog: { ...catalog(), site_name: ' ' } })),
    ).toBeNull()
  })

  it('已加载页只投影去重后的实际渠道 ID', () => {
    const items = [
      item({ id: 1, catalog: catalog('s2') }),
      item({ id: 2, round: 2, catalog: catalog('s2') }),
      item({ id: 3, lineId: 'l2', catalog: catalog('s1') }),
      item({ id: 4, lineId: 'l3', catalog: catalog('s1', 'g-other') }),
      hiddenItem(),
    ]
    expect(projectEvidenceSites(items)).toEqual([
      { siteId: 's1', siteName: '站点 s1' },
      { siteId: 's2', siteName: '站点 s2' },
    ])
  })
})

describe('模型卡片聚合', () => {
  it('同一模型在不同渠道/分组、不同来源各自一张卡；隐藏记录不出现', () => {
    const items = [
      item({ id: 1, lineId: 'l1', groupId: 'g1', catalog: catalog('s1', 'g1') }),
      item({
        id: 2,
        lineId: 'l2',
        groupId: 'g2',
        catalog: catalog('s1', 'g2'),
        checks: [check('candy', { samples: [sample()] })],
      }),
      item({
        id: 3,
        lineId: 'l1',
        groupId: 'g1',
        source: 'simulation',
        catalog: catalog('s1', 'g1'),
        outcome: 'insufficient_evidence',
        checks: [check('candy', { outcome: 'insufficient_evidence', samples: [sample()] })],
      }),
      hiddenItem(),
    ]
    const cards = buildModelCards(items, DEFAULT_CARD_CHECKS)
    expect(cards).toHaveLength(3)
    expect(cards.map((card) => card.lineId).sort()).toEqual(['l1', 'l1', 'l2'])
    expect(cards.map((card) => card.source).sort()).toEqual([
      'authorized_trial',
      'authorized_trial',
      'simulation',
    ])
    const g2 = cards.find((card) => card.groupId === 'g2')!
    expect(g2.catalog?.siteId).toBe('s1')
    expect(g2.catalog?.groupName).toBe('分组 g2')
  })

  it('映射/期望模型版本不同的证据不合并成一张卡', () => {
    const cards = buildModelCards(
      [
        item({ id: 1, mappingVersion: 'm1' }),
        item({ id: 2, round: 2, mappingVersion: 'm2' }),
      ],
      DEFAULT_CARD_CHECKS,
    )
    expect(cards).toHaveLength(2)
    expect(cards.map((card) => card.mappingVersion).sort()).toEqual(['m1', 'm2'])
  })

  it('默认只看常用测项：可用性与生图不进入默认卡片', () => {
    const cards = buildModelCards(
      [
        item({
          id: 1,
          checks: [
            check('availability'),
            check('candy'),
            check('image_generation'),
          ],
        }),
      ],
      DEFAULT_CARD_CHECKS,
    )
    expect(cards).toHaveLength(1)
    expect(cards[0]!.checks.map((entry) => entry.kind)).toEqual(['candy'])
    expect(DEFAULT_CARD_CHECKS).not.toContain('availability')
    expect(DEFAULT_CARD_CHECKS).not.toContain('image_generation')
  })

  it('通过率按该测项自己的完成轮次计算；零与缺失分开', () => {
    const passed = check('availability', {
      outcome: 'passed',
      statistics: { attempted: 2, successful: 2, cache_fields_present: 0, cache_hits: 0, minimum_latency_ms: 1, maximum_latency_ms: 2, observation_ms: 10 },
    })
    const failed = check('availability', {
      outcome: 'failed',
      statistics: { attempted: 2, successful: 0, cache_fields_present: 0, cache_hits: 0, minimum_latency_ms: 1, maximum_latency_ms: 2, observation_ms: 10 },
    })
    const cards = buildModelCards(
      [
        item({ id: 1, checks: [passed] }),
        item({ id: 2, round: 2, recordedAt: '2026-12-02T10:00:00Z', checks: [failed] }),
      ],
      ['availability'],
    )
    const summary = cards[0]!.checks[0]!
    expect(summary.rate).toBe('50%')
    expect(summary.passed).toBe(1)
    expect(summary.failed).toBe(1)
    expect(summary.validRate).toBe('50%')
    expect(summary.latestOutcome).toBe('failed')
  })

  it('没有已测证据时留 —；有 0 值时保留 0', () => {
    const cards = buildModelCards(
      [
        item({
          id: 1,
          checks: [
            check('candy', {
              samples: [sample({ score: 0 }), sample({ sample_id: 'sample-2', score: 100 })],
              statistics: { attempted: 2, successful: 2, cache_fields_present: 0, cache_hits: 0, minimum_latency_ms: 1, maximum_latency_ms: 2, observation_ms: 10 },
            }),
            check('cache_stability', {
              outcome: 'failed',
              reason: 'cache_policy_failed',
              statistics: { attempted: 3, successful: 3, cache_fields_present: 0, cache_hits: 0, minimum_latency_ms: 1, maximum_latency_ms: 2, observation_ms: 10 },
            }),
          ],
        }),
      ],
      ['candy', 'cache_stability', 'veridrop'],
    )
    const [card] = cards
    const candy = card!.checks.find((entry) => entry.kind === 'candy')!
    expect(candy.candyCorrect).toBe(1)
    expect(candy.candyEvaluated).toBe(2)
    const cache = card!.checks.find((entry) => entry.kind === 'cache_stability')!
    expect(cache.cacheUnknown).toBe(true)
    expect(cache.cacheHits).toBe(0)
    // 字段未知不等于未命中。
    expect(cache.latestOutcome).toBe('failed')
    const veridrop = card!.checks.find((entry) => entry.kind === 'veridrop')
    expect(veridrop).toBeUndefined()
  })

  it('缓存命中/有字段样本按样本统计展示，0 命中仍是 0', () => {
    const cards = buildModelCards(
      [
        item({
          checks: [
            check('cache_stability', {
              outcome: 'passed',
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
          ],
        }),
      ],
      ['cache_stability'],
    )
    const cache = cards[0]!.checks[0]!
    expect(cache.cacheUnknown).toBe(false)
    expect(cache.cacheFields).toBe(3)
    expect(cache.cacheHits).toBe(0)
  })

  it('Veridrop 只接受 0..100 的整数样本分数，并标记最近样本', () => {
    const cards = buildModelCards(
      [
        item({
          checks: [
            check('veridrop', {
              outcome: 'insufficient_evidence',
              samples: [
                sample({ sample_id: 'v-1', score: 0, ended_at_ms: 10 }),
                sample({ sample_id: 'v-2', score: 73, ended_at_ms: 20 }),
                sample({ sample_id: 'v-3', score: 101, ended_at_ms: 30 }),
                sample({ sample_id: 'v-4', score: 3.5, ended_at_ms: 40 }),
              ],
            }),
          ],
        }),
      ],
      ['veridrop'],
    )
    const summary = cards[0]!.checks[0]!
    expect(summary.veridropScore).toBe(73)
    expect(summary.veridropSampleId).toBe('v-2')
    expect(summary.rate).toBeNull()
  })

  it('模型验真只按完成轮次算百分率，不从指纹附录借准确率', () => {
    const cards = buildModelCards(
      [
        item({
          checks: [
            check('model_authenticity', {
              outcome: 'insufficient_evidence',
              reason: 'ranked_candidates_only',
              samples: [sample({ sample_id: 'ModelAuthenticity-1' })],
              statistics: {
                attempted: 3,
                successful: 3,
                cache_fields_present: 0,
                cache_hits: 0,
                minimum_latency_ms: 1,
                maximum_latency_ms: 2,
                observation_ms: 10,
                // 非白名单字段也不会被当作准确率。
                fingerprint: { candidates: [{ score: 0.98, probability: 0.99 }] },
              } as CheckEvidence['statistics'],
            }),
          ],
        }),
      ],
      ['model_authenticity'],
    )
    const summary = cards[0]!.checks[0]!
    expect(summary.rate).toBeNull()
    expect(summary.latestOutcome).toBe('insufficient_evidence')
    expect(summary.validRate).toBe('100%')
  })

  it('测项版本混合时不产出一个合并比率，列出各版本轮次', () => {
    const cards = buildModelCards(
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
    const summary = cards[0]!.checks[0]!
    expect(summary.versionMixed).toBe(true)
    expect(summary.rate).toBeNull()
    expect(summary.latestOutcome).toBeNull()
    expect(summary.versions).toEqual([
      { version: '1', rounds: 1 },
      { version: '2', rounds: 1 },
    ])
  })

  it('卡片指标缺失时留 —，请求数不与其它测项相加', () => {
    const cards = buildModelCards([item()], DEFAULT_CARD_CHECKS)
    expect(cardMetricValue(cards[0]!, 'requests')).toBe('1')
    expect(cardMetricValue(cards[0]!, 'last_seen')).not.toBe('—')
  })
})

describe('HTML 绘画静态预览', () => {
  const drawingCheck = (samplePartial: Partial<EvidenceSample> = {}) =>
    check('html_drawing', {
      outcome: 'insufficient_evidence',
      reason: 'manual_review_required',
      samples: [sample({ sample_id: 'HtmlDrawing-1', ...samplePartial })],
    })

  it('严格一致的预览引用才返回；轮次、样本与来源都要对上', () => {
    const valid = item({
      round: 2,
      checks: [drawingCheck()],
      preview: { round: 2, sample_id: 'HtmlDrawing-1' },
    })
    expect(readDrawingPreview(valid)).toEqual({
      jobId: 'job-1',
      round: 2,
      sampleId: 'HtmlDrawing-1',
    })

    expect(
      readDrawingPreview(
        item({ round: 2, checks: [drawingCheck()], preview: { round: 1, sample_id: 'HtmlDrawing-1' } }),
      ),
    ).toBeNull()
    expect(
      readDrawingPreview(
        item({ round: 2, checks: [drawingCheck()], preview: { round: 2, sample_id: 'HtmlDrawing-2' } }),
      ),
    ).toBeNull()
    expect(
      readDrawingPreview(
        item({
          round: 2,
          checks: [drawingCheck({ request_attempted: false, http_status: null })],
          preview: { round: 2, sample_id: 'HtmlDrawing-1' },
        }),
      ),
    ).toBeNull()
    expect(
      readDrawingPreview(
        item({
          round: 2,
          checks: [drawingCheck()],
          preview: { round: 2, sample_id: 'HtmlDrawing-1', url: 'https://evil.test/x.png' },
        }),
      ),
    ).toBeNull()
  })

  it('条目级 drawing_preview 也可读；证据级显式 null 时不回退', () => {
    const atItem = item({
      round: 2,
      checks: [drawingCheck()],
      itemPreview: { round: 2, sample_id: 'HtmlDrawing-1' },
    })
    expect(readDrawingPreview(atItem)?.sampleId).toBe('HtmlDrawing-1')

    const explicitNull = item({
      round: 2,
      checks: [drawingCheck()],
      preview: null,
      itemPreview: { round: 2, sample_id: 'HtmlDrawing-1' },
    })
    expect(readDrawingPreview(explicitNull)).toBeNull()
  })

  it('预览地址只由任务、轮次与样本 ID 构造，并做同源编码', () => {
    expect(drawingPreviewUrl('job-1', 3, 'HtmlDrawing-1')).toBe(
      '/api/v1/quality/jobs/job-1/drawing-preview?round=3&sample_id=HtmlDrawing-1',
    )
    expect(drawingPreviewUrl('job/1', 3, 'HtmlDrawing/1')).toBe(
      '/api/v1/quality/jobs/job%2F1/drawing-preview?round=3&sample_id=HtmlDrawing%2F1',
    )
    expect(drawingPreviewUrl('job 1', 3, 'HtmlDrawing-1')).toBeNull()
    expect(drawingPreviewUrl('job-1', 3, 'Html Drawing 1')).toBeNull()
    expect(drawingPreviewUrl('job-1', 0, 'HtmlDrawing-1')).toBeNull()
    expect(drawingPreviewUrl('job-1', 2.5, 'HtmlDrawing-1')).toBeNull()
    expect(drawingPreviewUrl('job-1', 3, '')).toBeNull()
    expect(drawingPreviewUrl('javascript:alert(1)', 3, 'HtmlDrawing-1')).toBeNull()
  })
})

describe('列表设置偏好', () => {
  function memoryStorage(): PreferenceStorage & { data: Map<string, string> } {
    const data = new Map<string, string>()
    return {
      data,
      getItem: (key) => data.get(key) ?? null,
      setItem: (key, value) => {
        data.set(key, value)
      },
    }
  }

  it('只接受白名单键；未知键、重复项和坏 JSON 都回退', () => {
    expect(
      parseCardPreferences({
        v: 1,
        checks: ['candy', 'bogus', 'candy', 'availability'],
        metrics: ['requests', 'evil', 'requests'],
      }),
    ).toEqual({ checks: ['availability', 'candy'], metrics: ['requests'] })

    expect(parseCardPreferences('{not json')).toEqual(DEFAULT_CARD_PREFERENCES)
    expect(parseCardPreferences({ v: 2, checks: ['candy'] })).toEqual(DEFAULT_CARD_PREFERENCES)
    expect(parseCardPreferences({ v: 1, checks: 'candy' })).toEqual({
      checks: [...DEFAULT_CARD_CHECKS],
      metrics: [...DEFAULT_CARD_METRICS],
    })
    // 显式清空是有效选择。
    expect(parseCardPreferences({ v: 1, checks: [], metrics: [] })).toEqual({
      checks: [],
      metrics: [],
    })
  })

  it('按账号字符串隔离；无账号不读写', () => {
    const storage = memoryStorage()
    expect(readCardPreferences(storage, null)).toEqual(DEFAULT_CARD_PREFERENCES)
    expect(writeCardPreferences(storage, null, { checks: ['candy'], metrics: [] })).toBe(false)
    expect(storage.data.size).toBe(0)

    expect(cardPreferencesKey(' 42 ')).toBe('admin-web.quality-card-preferences.v1:42')
    expect(writeCardPreferences(storage, '42', { checks: ['candy'], metrics: ['last_seen'] })).toBe(true)
    expect(writeCardPreferences(storage, '43', { checks: [], metrics: [] })).toBe(true)
    expect(readCardPreferences(storage, '42')).toEqual({ checks: ['candy'], metrics: ['last_seen'] })
    expect(readCardPreferences(storage, '43')).toEqual({ checks: [], metrics: [] })

    const written = JSON.parse(storage.data.get('admin-web.quality-card-preferences.v1:42')!) as Record<string, unknown>
    expect(Object.keys(written).sort()).toEqual(['checks', 'metrics', 'v'])
    expect(written.checks).toEqual(['candy'])
  })

  it('损坏的存储值回退默认值而不抛错', () => {
    const storage = memoryStorage()
    storage.data.set('admin-web.quality-card-preferences.v1:42', '{"v":1,"checks":["bogus"]}')
    expect(readCardPreferences(storage, '42')).toEqual({ checks: [], metrics: [...DEFAULT_CARD_METRICS] })
  })
})
