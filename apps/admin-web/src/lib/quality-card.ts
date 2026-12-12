import {
  isVisibleEvidence,
  type CheckEvidence,
  type CheckKind,
  type EvidenceItem,
  type EvidenceSample,
  type ModelBinding,
  type Outcome,
  type Source,
  type VisibleEvidenceItem,
} from '@/api/quality'
import { formatEpochMs, formatInt, formatPercent } from './quality-format'

// 模型卡片：默认结果视图。
//
// 口径（与证据抽屉、趋势图一致，但不互相替代）：
// - 一张卡片只代表精确的来源 + 线路 + 分组 + 请求模型 + 映射版本；
//   同一模型在不同渠道/分组各自一张卡，版本不同的证据不合并成一个数。
// - 只用 isVisibleEvidence 为真的记录；隐藏历史不进卡片，也不补 0。
// - 每个测项只取它自己的样本与统计；没有已测证据显示“—”，
//   正数 0 与缺失必须能区分。
// - Veridrop 只认服务器给的 0..100 样本分数；不用通过率或指纹概率顶替。
// - 模型验真只按该测项自己的完成轮次算百分比；指纹排名不是准确率。
// - 渠道/分组来自可选的 item.catalog（未知字段），必须严格校验并与快照的
//   group_id 一致；无效时只显示“未关联/已知分组键”，不按名称猜身份。

export const CARD_CHECK_ORDER: readonly CheckKind[] = [
  'availability',
  'candy',
  'cache_stability',
  'model_authenticity',
  'veridrop',
  'html_drawing',
  'image_generation',
]

/** 默认只看常用测项；生图与可用性可在「列表设置」里勾选。 */
export const DEFAULT_CARD_CHECKS: readonly CheckKind[] = [
  'candy',
  'cache_stability',
  'model_authenticity',
  'veridrop',
  'html_drawing',
]

export const CARD_METRIC_ORDER = ['requests', 'last_seen'] as const
export type CardMetricKey = (typeof CARD_METRIC_ORDER)[number]

export const DEFAULT_CARD_METRICS: readonly CardMetricKey[] = ['requests']

export interface CardPreferences {
  checks: CheckKind[]
  metrics: CardMetricKey[]
}

export const DEFAULT_CARD_PREFERENCES: CardPreferences = {
  checks: [...DEFAULT_CARD_CHECKS],
  metrics: [...DEFAULT_CARD_METRICS],
}

/** localStorage 只存白名单键；按账号字符串隔离，无账号不持久化。 */
export const CARD_PREFERENCES_PREFIX = 'admin-web.quality-card-preferences.v1:'
const CARD_PREFERENCES_VERSION = 1

export function cardPreferencesKey(owner: string | null | undefined): string | null {
  const value = typeof owner === 'string' ? owner.trim() : ''
  return value ? `${CARD_PREFERENCES_PREFIX}${value}` : null
}

type Dict = Record<string, unknown>

function isDict(value: unknown): value is Dict {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function isCardCheck(value: unknown): value is CheckKind {
  return typeof value === 'string' && (CARD_CHECK_ORDER as readonly string[]).includes(value)
}

function isCardMetric(value: unknown): value is CardMetricKey {
  return typeof value === 'string' && (CARD_METRIC_ORDER as readonly string[]).includes(value)
}

function uniqueChecks(value: readonly unknown[]): CheckKind[] {
  const seen = new Set<CheckKind>()
  for (const entry of value) {
    if (isCardCheck(entry)) seen.add(entry)
  }
  return [...seen].sort(
    (a, b) => CARD_CHECK_ORDER.indexOf(a) - CARD_CHECK_ORDER.indexOf(b),
  )
}

function uniqueMetrics(value: readonly unknown[]): CardMetricKey[] {
  const seen = new Set<CardMetricKey>()
  for (const entry of value) {
    if (isCardMetric(entry)) seen.add(entry)
  }
  return [...seen].sort(
    (a, b) => CARD_METRIC_ORDER.indexOf(a) - CARD_METRIC_ORDER.indexOf(b),
  )
}

/**
 * 解析已保存的偏好。只接受白名单键；版本必须匹配。
 * JSON 损坏、结构不对或字段缺失都回退默认值，不猜、不保留未知键。
 */
export function parseCardPreferences(raw: unknown): CardPreferences {
  let value = raw
  if (typeof value === 'string') {
    try {
      value = JSON.parse(value)
    } catch {
      return { ...DEFAULT_CARD_PREFERENCES, checks: [...DEFAULT_CARD_CHECKS], metrics: [...DEFAULT_CARD_METRICS] }
    }
  }
  if (!isDict(value) || value.v !== CARD_PREFERENCES_VERSION) {
    return { ...DEFAULT_CARD_PREFERENCES, checks: [...DEFAULT_CARD_CHECKS], metrics: [...DEFAULT_CARD_METRICS] }
  }
  const checks = Array.isArray(value.checks) ? uniqueChecks(value.checks) : [...DEFAULT_CARD_CHECKS]
  const metrics = Array.isArray(value.metrics) ? uniqueMetrics(value.metrics) : [...DEFAULT_CARD_METRICS]
  return { checks, metrics }
}

export interface PreferenceStorage {
  getItem(key: string): string | null
  setItem(key: string, value: string): void
}

function defaultStorage(): PreferenceStorage | null {
  try {
    return typeof localStorage === 'undefined' ? null : localStorage
  } catch {
    return null
  }
}

/** 无账号（null/空串）返回默认值且不读写任何存储。 */
export function readCardPreferences(
  storage: PreferenceStorage | null | undefined,
  owner: string | null | undefined,
): CardPreferences {
  const key = cardPreferencesKey(owner)
  const target = storage ?? defaultStorage()
  if (!key || !target) {
    return { ...DEFAULT_CARD_PREFERENCES, checks: [...DEFAULT_CARD_CHECKS], metrics: [...DEFAULT_CARD_METRICS] }
  }
  try {
    const raw = target.getItem(key)
    return raw === null ? parseCardPreferences(null) : parseCardPreferences(raw)
  } catch {
    return { ...DEFAULT_CARD_PREFERENCES, checks: [...DEFAULT_CARD_CHECKS], metrics: [...DEFAULT_CARD_METRICS] }
  }
}

/** 保存白名单键。无账号或存储不可用时返回 false，且不抛错。 */
export function writeCardPreferences(
  storage: PreferenceStorage | null | undefined,
  owner: string | null | undefined,
  preferences: CardPreferences,
): boolean {
  const key = cardPreferencesKey(owner)
  const target = storage ?? defaultStorage()
  if (!key || !target) return false
  const payload = {
    v: CARD_PREFERENCES_VERSION,
    checks: uniqueChecks(preferences.checks),
    metrics: uniqueMetrics(preferences.metrics),
  }
  try {
    target.setItem(key, JSON.stringify(payload))
    return true
  } catch {
    return false
  }
}

// ---- 渠道/分组投影 ----

const CATALOG_KEYS = ['site_id', 'site_name', 'group_id', 'group_name'] as const
const SAFE_ID = /^[-A-Za-z0-9_./:]{1,128}$/

export interface EvidenceCatalog {
  siteId: string
  siteName: string
  groupId: string
  groupName: string
}

function hasExactKeys(value: Dict, keys: readonly string[]): boolean {
  const own = Object.keys(value)
  return own.length === keys.length && keys.every((key) => Object.prototype.hasOwnProperty.call(value, key))
}

function isSafeId(value: unknown): value is string {
  return typeof value === 'string' && SAFE_ID.test(value)
}

function isDisplayName(value: unknown): value is string {
  return (
    typeof value === 'string' &&
    value.trim().length > 0 &&
    value.length <= 200 &&
    !/[\u0000-\u001f\u007f]/.test(value)
  )
}

/**
 * 严格读取可选 item.catalog。
 * 先要求这是可展示证据，再要求四个字段齐全、来源一致且 group_id 与快照一致；
 * 任何一项不符合都返回 null，由界面显示“未关联/已知分组键”。
 */
export function readEvidenceCatalog(item: EvidenceItem): EvidenceCatalog | null {
  if (!isVisibleEvidence(item)) return null
  const raw = (item as EvidenceItem & { catalog?: unknown }).catalog
  if (!isDict(raw) || !hasExactKeys(raw, CATALOG_KEYS)) return null
  if (!isSafeId(raw.site_id) || !isSafeId(raw.group_id)) return null
  if (!isDisplayName(raw.site_name) || !isDisplayName(raw.group_name)) return null
  if (raw.group_id !== item.snapshot.binding.group_id) return null
  return {
    siteId: raw.site_id,
    siteName: raw.site_name.trim(),
    groupId: raw.group_id,
    groupName: raw.group_name.trim(),
  }
}

/** 已加载页里的渠道投影：只包含能严格核对的实际 ID。 */
export interface EvidenceSiteProjection {
  siteId: string
  siteName: string
}

export function projectEvidenceSites(items: readonly EvidenceItem[]): EvidenceSiteProjection[] {
  const sites = new Map<string, EvidenceSiteProjection>()
  for (const item of items) {
    const catalog = readEvidenceCatalog(item)
    if (!catalog) continue
    if (!sites.has(catalog.siteId)) {
      sites.set(catalog.siteId, { siteId: catalog.siteId, siteName: catalog.siteName })
    }
  }
  return [...sites.values()].sort(
    (a, b) => a.siteName.localeCompare(b.siteName, 'zh-Hans-CN') || a.siteId.localeCompare(b.siteId),
  )
}

// ---- 绘画静态预览 ----

const DRAWING_PREVIEW_KEYS = ['round', 'sample_id'] as const
const SAFE_ROUND_MAX = 10_000

export interface DrawingPreviewRef {
  jobId: string
  round: number
  sampleId: string
}

function sameBinding(raw: unknown, expected: ModelBinding): boolean {
  if (!isDict(raw)) return false
  const keys = ['line_id', 'group_id', 'request_model', 'expected_model', 'mapping_version'] as const
  if (!hasExactKeys(raw, keys)) return false
  return keys.every((key) => typeof raw[key] === 'string' && raw[key] === expected[key])
}

/** 一轮请求已完成：发出请求且有终止 HTTP 观察；绘画仍可能是待人工复核。 */
function isCompletedSample(sample: EvidenceSample): boolean {
  return (
    sample.request_attempted === true &&
    sample.http_status !== null &&
    (sample.outcome === 'passed' ||
      sample.outcome === 'failed' ||
      sample.outcome === 'insufficient_evidence')
  )
}

function readPreviewField(holder: unknown): unknown {
  if (!isDict(holder)) return undefined
  return holder.drawing_preview
}

/**
 * 严格读取可选 drawing_preview（证据或条目上的未知字段）。
 * 必须：可展示证据、来源一致、绑定一致、轮次一致，
 * 且 sample_id 对应该轮 HTML 绘画测项里真实完成的样本。
 * 只用于同源预览 URL；不解析、不执行、不内嵌任何原始 HTML。
 */
export function readDrawingPreview(item: EvidenceItem): DrawingPreviewRef | null {
  if (!isVisibleEvidence(item)) return null
  const evidence = item.evidence
  const snapshot = item.snapshot
  if (item.source !== evidence.source || item.source !== snapshot.source) return null
  if (evidence.round !== item.round || item.round < 1 || item.round > SAFE_ROUND_MAX) return null
  if (!sameBinding(evidence.binding, snapshot.binding)) return null
  if (!isSafeId(item.job_id)) return null

  const fromEvidence = readPreviewField(evidence)
  const raw = fromEvidence !== undefined ? fromEvidence : readPreviewField(item)
  if (!isDict(raw) || !hasExactKeys(raw, DRAWING_PREVIEW_KEYS)) return null
  const round = raw.round
  const sampleId = raw.sample_id
  if (
    typeof round !== 'number' ||
    !Number.isSafeInteger(round) ||
    round !== item.round ||
    round !== evidence.round
  ) {
    return null
  }
  if (!isSafeId(sampleId)) return null

  const check = evidence.checks.find((entry) => entry.kind === 'html_drawing')
  if (!check) return null
  const sample = check.samples.find((entry) => entry.sample_id === sampleId)
  if (!sample || !isCompletedSample(sample)) return null

  return { jobId: item.job_id, round: item.round, sampleId }
}

/**
 * 只从 job_id、轮次与样本 ID 构造同源预览地址。
 * 不从用户、证据或响应里取任意 URL；参数不合法返回 null，界面不挂载图片。
 */
export function drawingPreviewUrl(
  jobId: string,
  round: number,
  sampleId: string,
): string | null {
  if (!isSafeId(jobId) || !isSafeId(sampleId)) return null
  if (!Number.isSafeInteger(round) || round < 1 || round > SAFE_ROUND_MAX) return null
  return `/api/v1/quality/jobs/${encodeURIComponent(jobId)}/drawing-preview?round=${round}&sample_id=${encodeURIComponent(sampleId)}`
}

// ---- 卡片聚合 ----

export interface DrawingSampleStatus {
  sampleId: string
  outcome: Outcome
  completed: boolean
}

export interface CardCheckSummary {
  kind: CheckKind
  /** 该测项在这张卡片里的轮次数。 */
  rounds: number
  attempted: number
  successful: number
  passed: number
  failed: number
  other: number
  /** 完成轮次的通过率；没有完成轮次或版本混合时为 null。 */
  rate: string | null
  /** 该测项自己的成功样本覆盖；没有尝试样本或版本混合时为 null。 */
  validRate: string | null
  latestOutcome: Outcome | null
  latestReason: string | null
  versionMixed: boolean
  versions: { version: string; rounds: number }[]
  bankMixed: boolean
  bankVersions: { version: string; rounds: number }[]
  cacheFields: number
  cacheHits: number
  /** 有字段样本为 0：字段未知，不计为未命中。 */
  cacheUnknown: boolean
  /** 答对 / 已评估样本；没有样本级证据时为 null。 */
  candyCorrect: number | null
  candyEvaluated: number | null
  /** 服务器合法 0..100 的最近样本分数；没有时为 null。 */
  veridropScore: number | null
  veridropSampleId: string | null
  /** 最近一轮 HTML 绘画样本状态（只展示状态，不展示作品正文）。 */
  drawingRound: number | null
  drawingSamples: DrawingSampleStatus[]
  drawingPreview: DrawingPreviewRef | null
}

export interface ModelCard {
  key: string
  source: Source
  lineId: string
  groupId: string
  requestModel: string
  expectedModel: string
  mappingVersion: string
  catalog: EvidenceCatalog | null
  rounds: number
  requests: number
  latestRecordedAtMs: number | null
  checks: CardCheckSummary[]
}

const ARTIFACT_KINDS: readonly CheckKind[] = ['model_authenticity', 'veridrop', 'html_drawing', 'image_generation']

function safeInteger(value: number | null | undefined): number {
  return typeof value === 'number' && Number.isFinite(value) && value >= 0 ? Math.trunc(value) : 0
}

function recordTime(value: string): number | null {
  const ms = Date.parse(value)
  return Number.isNaN(ms) ? null : ms
}

interface CheckAccumulator {
  kind: CheckKind
  rounds: number
  attempted: number
  successful: number
  passed: number
  failed: number
  other: number
  versions: Map<string, number>
  banks: Map<string, number>
  cacheFields: number
  cacheHits: number
  samples: EvidenceSample[]
  latestMs: number | null
  latestOutcome: Outcome | null
  latestReason: string | null
  drawingMs: number | null
  drawingSamples: DrawingSampleStatus[]
  drawingRound: number | null
  drawingPreview: DrawingPreviewRef | null
}

function accumulator(kind: CheckKind): CheckAccumulator {
  return {
    kind,
    rounds: 0,
    attempted: 0,
    successful: 0,
    passed: 0,
    failed: 0,
    other: 0,
    versions: new Map(),
    banks: new Map(),
    cacheFields: 0,
    cacheHits: 0,
    samples: [],
    latestMs: null,
    latestOutcome: null,
    latestReason: null,
    drawingMs: null,
    drawingSamples: [],
    drawingRound: null,
    drawingPreview: null,
  }
}

function versionList(map: Map<string, number>): { version: string; rounds: number }[] {
  return [...map.entries()]
    .map(([version, rounds]) => ({ version, rounds }))
    .sort((a, b) => a.version.localeCompare(b.version))
}

function veridropSample(samples: readonly EvidenceSample[]): EvidenceSample | null {
  let latest: EvidenceSample | null = null
  for (const sample of samples) {
    const score = sample.score
    if (typeof score !== 'number' || !Number.isInteger(score) || score < 0 || score > 100) continue
    if (!latest || sample.ended_at_ms >= latest.ended_at_ms) latest = sample
  }
  return latest
}

/** 糖果答对/已评估：优先样本分数（服务器只给 100/0），没有分数时只认答案判定。 */
function candyCounts(samples: readonly EvidenceSample[]): {
  correct: number | null
  evaluated: number | null
} {
  const scored = samples.filter(
    (sample) => typeof sample.score === 'number' && Number.isFinite(sample.score),
  )
  if (scored.length > 0) {
    return {
      correct: scored.filter((sample) => sample.score === 100).length,
      evaluated: scored.length,
    }
  }
  const evaluated = samples.filter(
    (sample) =>
      sample.outcome === 'passed' ||
      (sample.outcome === 'failed' && sample.reason === 'candy_incorrect'),
  )
  return evaluated.length === 0
    ? { correct: null, evaluated: null }
    : { correct: evaluated.filter((sample) => sample.outcome === 'passed').length, evaluated: evaluated.length }
}

function summariseCheck(acc: CheckAccumulator): CardCheckSummary {
  const versionMixed = acc.versions.size > 1
  const bankMixed = acc.banks.size > 1
  const mixed = versionMixed || bankMixed
  const done = acc.passed + acc.failed
  const candy = mixed ? { correct: null, evaluated: null } : candyCounts(acc.samples)
  const veridrop = mixed ? null : veridropSample(acc.samples)
  return {
    kind: acc.kind,
    rounds: acc.rounds,
    attempted: acc.attempted,
    successful: acc.successful,
    passed: acc.passed,
    failed: acc.failed,
    other: acc.other,
    rate: mixed ? null : formatPercent(acc.passed, done),
    validRate: mixed ? null : formatPercent(acc.successful, acc.attempted),
    latestOutcome: mixed ? null : acc.latestOutcome,
    latestReason: mixed ? null : acc.latestReason,
    versionMixed,
    versions: versionList(acc.versions),
    bankMixed,
    bankVersions: versionList(acc.banks),
    cacheFields: acc.cacheFields,
    cacheHits: acc.cacheHits,
    cacheUnknown: acc.cacheFields === 0,
    candyCorrect: candy.correct,
    candyEvaluated: candy.evaluated,
    veridropScore: veridrop ? (veridrop.score ?? null) : null,
    veridropSampleId: veridrop ? veridrop.sample_id : null,
    drawingRound: acc.drawingRound,
    drawingSamples: acc.drawingSamples,
    drawingPreview: acc.drawingPreview,
  }
}

interface CardAccumulator {
  key: string
  source: Source
  lineId: string
  groupId: string
  requestModel: string
  expectedModel: string
  mappingVersion: string
  catalogs: Map<string, EvidenceCatalog>
  rounds: number
  requests: number
  latestRecordedAtMs: number | null
  checks: Map<CheckKind, CheckAccumulator>
}

function cardKey(item: VisibleEvidenceItem): string {
  const binding = item.evidence.binding
  return [
    item.source,
    item.line_id,
    binding.group_id,
    binding.request_model,
    binding.mapping_version,
    binding.expected_model,
  ].join('\u0000')
}

function addCheck(
  acc: CheckAccumulator,
  check: CheckEvidence,
  item: VisibleEvidenceItem,
  itemMs: number | null,
): void {
  acc.rounds += 1
  const stats = check.statistics
  acc.attempted += safeInteger(stats?.attempted)
  acc.successful += safeInteger(stats?.successful)
  acc.cacheFields += safeInteger(stats?.cache_fields_present)
  acc.cacheHits += safeInteger(stats?.cache_hits)
  switch (check.outcome) {
    case 'passed':
      acc.passed += 1
      break
    case 'failed':
      acc.failed += 1
      break
    case 'insufficient_evidence':
    case 'not_configured':
    case 'not_applicable':
    case 'budget_exhausted':
      acc.other += 1
      break
  }
  const version = typeof check.check_version === 'string' && check.check_version ? check.check_version : '—'
  acc.versions.set(version, (acc.versions.get(version) ?? 0) + 1)
  const bank =
    typeof check.sample_bank_version === 'string' && check.sample_bank_version
      ? check.sample_bank_version
      : '—'
  acc.banks.set(bank, (acc.banks.get(bank) ?? 0) + 1)
  acc.samples.push(...(Array.isArray(check.samples) ? check.samples : []))
  if (itemMs !== null && (acc.latestMs === null || itemMs >= acc.latestMs)) {
    acc.latestMs = itemMs
    acc.latestOutcome = check.outcome
    acc.latestReason = check.reason
  }
  if (check.kind === 'html_drawing' && itemMs !== null) {
    // 只取最近一轮的样本状态和预览；更早轮次仍可从证据抽屉查看。
    if (acc.drawingMs === null || itemMs > acc.drawingMs) {
      acc.drawingMs = itemMs
      acc.drawingRound = item.round
      acc.drawingSamples = (Array.isArray(check.samples) ? check.samples : []).map((sample) => ({
        sampleId: sample.sample_id,
        outcome: sample.outcome,
        completed: isCompletedSample(sample),
      }))
      const preview = readDrawingPreview(item)
      acc.drawingPreview =
        preview && preview.sampleId && acc.drawingSamples.some((sample) => sample.sampleId === preview.sampleId)
          ? preview
          : null
    }
  }
}

/**
 * 按精确身份聚合已加载的可见证据。
 * 隐藏记录不参与；选中测项之外的结果不进入卡片；版本混合的测项不产出合并比率。
 */
export function buildModelCards(
  items: readonly EvidenceItem[],
  selectedChecks: readonly CheckKind[],
): ModelCard[] {
  const selected = new Set(selectedChecks)
  const cards = new Map<string, CardAccumulator>()

  for (const item of items) {
    if (!isVisibleEvidence(item)) continue
    const binding = item.evidence.binding
    const key = cardKey(item)
    let card = cards.get(key)
    if (!card) {
      card = {
        key,
        source: item.source,
        lineId: item.line_id,
        groupId: binding.group_id,
        requestModel: binding.request_model,
        expectedModel: binding.expected_model,
        mappingVersion: binding.mapping_version,
        catalogs: new Map(),
        rounds: 0,
        requests: 0,
        latestRecordedAtMs: null,
        checks: new Map(),
      }
      cards.set(key, card)
    }
    const catalog = readEvidenceCatalog(item)
    if (catalog) card.catalogs.set(catalog.siteId, catalog)
    card.rounds += 1
    card.requests += safeInteger(item.evidence.requests_used)
    const itemMs = recordTime(item.recorded_at)
    if (itemMs !== null && (card.latestRecordedAtMs === null || itemMs > card.latestRecordedAtMs)) {
      card.latestRecordedAtMs = itemMs
    }
    for (const check of item.evidence.checks ?? []) {
      if (!selected.has(check.kind)) continue
      let acc = card.checks.get(check.kind)
      if (!acc) {
        acc = accumulator(check.kind)
        card.checks.set(check.kind, acc)
      }
      addCheck(acc, check, item, itemMs)
    }
  }

  return [...cards.values()]
    .map<ModelCard>((card) => {
      const catalogs = [...card.catalogs.values()]
      const checks = CARD_CHECK_ORDER.filter((kind) => card.checks.has(kind)).map((kind) =>
        summariseCheck(card.checks.get(kind)!),
      )
      return {
        key: card.key,
        source: card.source,
        lineId: card.lineId,
        groupId: card.groupId,
        requestModel: card.requestModel,
        expectedModel: card.expectedModel,
        mappingVersion: card.mappingVersion,
        // 同一张卡片出现不同站点时视为未关联，避免按名称猜身份。
        catalog: catalogs.length === 1 ? catalogs[0]! : null,
        rounds: card.rounds,
        requests: card.requests,
        latestRecordedAtMs: card.latestRecordedAtMs,
        checks,
      }
    })
    .sort(
      (a, b) =>
        (b.latestRecordedAtMs ?? -1) - (a.latestRecordedAtMs ?? -1) ||
        a.requestModel.localeCompare(b.requestModel, 'zh-Hans-CN') ||
        a.lineId.localeCompare(b.lineId),
    )
}

/** 卡片指标的展示值；缺失留空，不补 0。 */
export function cardMetricValue(card: ModelCard, metric: CardMetricKey): string {
  switch (metric) {
    case 'requests':
      return formatInt(card.requests)
    case 'last_seen':
      return formatEpochMs(card.latestRecordedAtMs)
  }
}

/** 该测项是否属于作品端口（只展示状态，不展示作品正文）。 */
export function isArtifactCheck(kind: CheckKind): boolean {
  return ARTIFACT_KINDS.includes(kind)
}
