// 渠道质量对比客户端：GET /api/v1/quality/plans/{key}/channel-comparison（channel-comparison-v1）。
//
// 契约来源：事项 #174 已冻结的后端合同评论 e2959 与 docs/quality-scheduler.md 的同名章节。
// 约定：
// - 身份只来自同源 HttpOnly 会话 cookie；不带 Authorization，不读取、不存储凭据。
// - 排行、趋势、分组汇总与分页明细全部由服务端计算；浏览器只做严格解析与展示，
//   不平均各组 P95，不用逐轮明细回算分母，也不会用预览或模拟数据补洞。
// - 响应必须自洽：与请求回显一致、计数可复算、状态与阈值一致，否则按 invalid_response 拒绝，
//   不展示一份无法对照的数字。
// - 分页只影响 evidence.items；每页响应里的排行、趋势与分组汇总都是服务端当次重新计算的结果。
// - 403 表示读取授权已撤销或不足：调用方必须丢弃此前读取的汇总。

import type {
  CheckKind,
  ModelBinding,
  Outcome,
  OutputPerformanceMode,
  OutputTokenSource,
  RoundEvidence,
  Source,
} from './quality'
import {
  bucketKey,
  SPEED_EXCLUSIONS,
  type OutputSpeed,
  type OutputSpeedBucket,
  type OutputSpeedExcluded,
  type SpeedMoment,
  type SpeedRate,
} from '@/lib/quality-speed'
import { isValidSiteId, QUALITY_BASE, QualityApiError } from './quality'
import { readErrorMessage, sendProtected, TransportError } from './http'
import type { QualityErrorKind, QualityRequestOptions } from './quality'
import { EVIDENCE_CHECK_KINDS, parseModelBinding, parseRoundEvidence } from './quality-round-evidence'
import { localDate, windowDates } from '@/lib/quality-comparison'

export const COMPARISON_CONTRACT_VERSION = 'channel-comparison-v1'
export const COMPARISON_TIMEOUT_MS = 12000
export const COMPARISON_DEFAULT_LIMIT = 50
export const COMPARISON_MAX_LIMIT = 100
/** 服务端每次最多处理的候选轮数；超过会返回 422，要求缩小窗口。 */
export const COMPARISON_MAX_ROUNDS = 1000
export const COMPARISON_MAX_CHANNELS = 32

export type ComparisonTimezone = 'UTC' | 'Asia/Shanghai' | 'Asia/Singapore'
export type MetricState = 'ready' | 'low_sample' | 'no_data'

/** 每个 summary 的可复算指标；null 与 0 含义不同，见各字段说明。 */
export interface ComparisonMetrics {
  rounds: number
  passed: number
  failed: number
  /** completed = passed + failed；证据不足、未配置、不适用、预算耗尽单列，不进分母。 */
  completed: number
  insufficient_evidence: number
  not_configured: number
  not_applicable: number
  budget_exhausted: number
  /** 无轮为 null；有轮但没有尝试为真实 0。 */
  attempted_samples: number | null
  timed_success_samples: number
  /** nearest-rank ceil(0.95*N)，只合并有计时的成功原始样本；无计时为 null。 */
  p95_latency_ms: number | null
  /** passed / completed，范围 0..1；没有完成轮为 null。 */
  pass_rate: number | null
  pass_rate_state: MetricState
  latency_state: MetricState
  attempts_state: MetricState
  /**
   * 输出测速（output_speed v1），服务端按完整授权范围聚合。键缺失 = 旧服务端未提供，
   * 显示为未测得；只在同一 (mode, output_token_source) 桶内比较。
   */
  output_speed?: OutputSpeed | null
}

export interface ComparisonScope {
  plan_key: string
  plan_version: number
  model: string
  check_kind: CheckKind
  source: Source
  from: string
  until: string
  timezone: ComparisonTimezone
  time_basis: 'recorded_at'
  executor_version: string
  check_version: string
  sample_bank_version: string
  mapping_version: string
}

export interface ComparisonExcluded {
  invalid_identity: number
  other_model: number
  other_source: number
  other_version: number
  missing_check: number
  invalid_evidence: number
}

export interface ComparisonCoverage {
  complete: boolean
  candidate_rounds: number
  included_rounds: number
  excluded: ComparisonExcluded
  maximum_rounds: number
  observed_at: string
}

export interface ComparisonThresholds {
  completed_rounds: number
  timed_success_samples: number
}

export interface ComparisonDaily {
  date: string
  summary: ComparisonMetrics
}

export interface ComparisonChannel {
  /** 目录无法精确确认归属时为 null（未知渠道）；不按名称猜测。 */
  channel_id: string | null
  channel_name: string | null
  summary: ComparisonMetrics
  daily: ComparisonDaily[]
}

export interface ComparisonRanking {
  pass_rate: string[]
  p95_latency_ms: string[]
  attempted_samples: string[]
}

export interface ComparisonSelection {
  channel_id: string | null
  unknown_channel: boolean
  date: string | null
}

export interface ComparisonGroup {
  channel_id: string | null
  group_id: string | null
  group_name: string | null
  summary: ComparisonMetrics
}

export interface ComparisonEvidenceItem {
  id: number
  job_id: string
  line_id: string
  round: number
  channel_id: string | null
  group_id: string | null
  recorded_at: string
  date: string
  binding: ModelBinding
  /** 所选测项在该轮的结果（不是整轮结论）。 */
  outcome: Outcome
  reason: string
  summary: ComparisonMetrics
  evidence: RoundEvidence
}

export interface ComparisonEvidencePage {
  items: ComparisonEvidenceItem[]
  total: number
  returned: number
  limit: number
  has_more: boolean
  next_after: number | null
}

export interface ChannelComparison {
  contract_version: typeof COMPARISON_CONTRACT_VERSION
  scope: ComparisonScope
  coverage: ComparisonCoverage
  thresholds: ComparisonThresholds
  channels: ComparisonChannel[]
  ranking: ComparisonRanking
  selection: ComparisonSelection
  groups: ComparisonGroup[]
  evidence: ComparisonEvidencePage
}

/** 必填 query：口径只来自浏览器已读到的证据，版本必须精确匹配，不选“最新”。 */
export interface ComparisonBase {
  planVersion: number
  /** 精确 expected_model。 */
  model: string
  checkKind: CheckKind
  source: Source
  from: string
  until: string
  timezone: ComparisonTimezone
  executorVersion: string
  checkVersion: string
  sampleBankVersion: string
  mappingVersion: string
}

/** 可选 query：渠道或日期只影响下钻；分页只影响 evidence.items。 */
export interface ComparisonDrillRequest {
  channelId: string | null
  unknownChannel: boolean
  date: string | null
  after: number | null
  limit: number
}

const DATE_PATTERN = /^\d{4}-\d{2}-\d{2}$/
const OUTCOMES: readonly Outcome[] = [
  'passed',
  'failed',
  'insufficient_evidence',
  'not_configured',
  'not_applicable',
  'budget_exhausted',
]
const CHECK_KINDS: readonly CheckKind[] = EVIDENCE_CHECK_KINDS
const SOURCES: readonly Source[] = ['authorized_trial', 'protocol_fixture', 'simulation']
const TIMEZONES: readonly ComparisonTimezone[] = ['UTC', 'Asia/Shanghai', 'Asia/Singapore']
const STATES: readonly MetricState[] = ['ready', 'low_sample', 'no_data']

function bad(): never {
  throw new QualityApiError('invalid_response')
}

type Dict = Record<string, unknown>

function dict(value: unknown): Dict {
  return typeof value === 'object' && value !== null && !Array.isArray(value) ? (value as Dict) : bad()
}

function count(value: unknown): number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0 ? value : bad()
}

function nullableCount(value: unknown): number | null {
  return value === null ? null : count(value)
}

function text(value: unknown): string {
  return typeof value === 'string' && value.length > 0 && value.length <= 200 ? value : bad()
}

function nullableText(value: unknown): string | null {
  return value === null ? null : text(value)
}

function oneOf<T extends string>(value: unknown, allowed: readonly T[]): T {
  return typeof value === 'string' && (allowed as readonly string[]).includes(value) ? (value as T) : bad()
}

function reason(value: unknown): string {
  return typeof value === 'string' && /^[a-z][a-z0-9_]{0,79}$/.test(value) ? value : bad()
}

function instant(value: unknown): string {
  return typeof value === 'string' && !Number.isNaN(Date.parse(value)) ? value : bad()
}

function stateFor(amount: number, minimum: number): MetricState {
  if (amount === 0) return 'no_data'
  return amount < minimum ? 'low_sample' : 'ready'
}

function parseMetrics(value: unknown, thresholds: ComparisonThresholds): ComparisonMetrics {
  const raw = dict(value)
  const metrics: ComparisonMetrics = {
    rounds: count(raw.rounds),
    passed: count(raw.passed),
    failed: count(raw.failed),
    completed: count(raw.completed),
    insufficient_evidence: count(raw.insufficient_evidence),
    not_configured: count(raw.not_configured),
    not_applicable: count(raw.not_applicable),
    budget_exhausted: count(raw.budget_exhausted),
    attempted_samples: nullableCount(raw.attempted_samples),
    timed_success_samples: count(raw.timed_success_samples),
    p95_latency_ms: nullableCount(raw.p95_latency_ms),
    pass_rate: null,
    pass_rate_state: oneOf(raw.pass_rate_state, STATES),
    latency_state: oneOf(raw.latency_state, STATES),
    attempts_state: oneOf(raw.attempts_state, STATES),
  }
  if (raw.pass_rate !== null) {
    const rate = raw.pass_rate
    if (typeof rate !== 'number' || !Number.isFinite(rate) || rate < 0 || rate > 1) bad()
    metrics.pass_rate = rate
  }
  const outcomes =
    metrics.passed +
    metrics.failed +
    metrics.insufficient_evidence +
    metrics.not_configured +
    metrics.not_applicable +
    metrics.budget_exhausted
  if (metrics.completed !== metrics.passed + metrics.failed) bad()
  if (metrics.rounds !== outcomes) bad()
  if ((metrics.rounds === 0) !== (metrics.attempted_samples === null)) bad()
  if ((metrics.timed_success_samples === 0) !== (metrics.p95_latency_ms === null)) bad()
  if ((metrics.completed === 0) !== (metrics.pass_rate === null)) bad()
  if (metrics.pass_rate !== null && Math.abs(metrics.pass_rate - metrics.passed / metrics.completed) > 1e-9) bad()
  if (metrics.pass_rate_state !== stateFor(metrics.completed, thresholds.completed_rounds)) bad()
  if (metrics.latency_state !== stateFor(metrics.timed_success_samples, thresholds.timed_success_samples)) bad()
  if (metrics.attempts_state !== stateFor(metrics.rounds, 1)) bad()
  // 旧服务端没有这个键：保持缺失，界面显示“未测得”，不当 0。
  if (Object.prototype.hasOwnProperty.call(raw, 'output_speed')) {
    metrics.output_speed = raw.output_speed === null ? null : parseOutputSpeed(raw.output_speed)
  }
  return metrics
}

const SPEED_MODES: readonly OutputPerformanceMode[] = ['text_stream', 'text_final', 'image_stream', 'image_final']
const SPEED_TOKEN_SOURCES: readonly OutputTokenSource[] = ['completion_tokens', 'output_tokens']

function parseRate(value: unknown, allowed: boolean): SpeedRate {
  const raw = dict(value)
  const rate: SpeedRate = {
    samples: count(raw.samples),
    tokens: count(raw.tokens),
    duration_ms: count(raw.duration_ms),
  }
  // 加权口径：零个有效样本就没有 token 与时长；有样本则总时长必须为正。
  if (rate.samples === 0 && (rate.tokens !== 0 || rate.duration_ms !== 0)) bad()
  if (rate.samples > 0 && rate.duration_ms === 0) bad()
  if (!allowed && rate.samples !== 0) bad()
  return rate
}

function parseMoment(value: unknown, allowed: boolean): SpeedMoment {
  const raw = dict(value)
  const moment: SpeedMoment = { samples: count(raw.samples), p95_ms: nullableCount(raw.p95_ms) }
  if ((moment.samples === 0) !== (moment.p95_ms === null)) bad()
  if (!allowed && moment.samples !== 0) bad()
  return moment
}

function parseOutputSpeed(value: unknown): OutputSpeed {
  const raw = dict(value)
  if (raw.version !== 1) bad()
  if (!Array.isArray(raw.buckets)) bad()
  const buckets = raw.buckets.map((entry): OutputSpeedBucket => {
    const item = dict(entry)
    const mode = oneOf(item.mode, SPEED_MODES)
    const source = item.output_token_source === null ? null : oneOf(item.output_token_source, SPEED_TOKEN_SOURCES)
    const hasUsage = source !== null
    return {
      mode,
      output_token_source: source,
      // 来源为空时仍可有时刻，但不凭此推速度。
      request: parseRate(item.request, hasUsage),
      post_first: parseRate(item.post_first, hasUsage && mode === 'text_stream'),
      first_text: parseMoment(item.first_text, mode === 'text_stream'),
      first_preview: parseMoment(item.first_preview, mode === 'image_stream'),
      final_image: parseMoment(item.final_image, mode === 'image_stream' || mode === 'image_final'),
    }
  })
  if (new Set(buckets.map(bucketKey)).size !== buckets.length) bad()
  const excludedRaw = dict(raw.excluded)
  const excluded = {} as OutputSpeedExcluded
  for (const key of SPEED_EXCLUSIONS) excluded[key] = count(excludedRaw[key])
  return { version: 1, buckets, excluded }
}

function parseScope(value: unknown, key: string, base: ComparisonBase): ComparisonScope {
  const raw = dict(value)
  const scope: ComparisonScope = {
    plan_key: text(raw.plan_key),
    plan_version: count(raw.plan_version),
    model: text(raw.model),
    check_kind: oneOf(raw.check_kind, CHECK_KINDS),
    source: oneOf(raw.source, SOURCES),
    from: instant(raw.from),
    until: instant(raw.until),
    timezone: oneOf(raw.timezone, TIMEZONES),
    time_basis: raw.time_basis === 'recorded_at' ? 'recorded_at' : bad(),
    executor_version: text(raw.executor_version),
    check_version: text(raw.check_version),
    sample_bank_version: text(raw.sample_bank_version),
    mapping_version: text(raw.mapping_version),
  }
  // 回显必须与请求一致：不一致说明读到的不是这次要比较的范围。
  const same =
    scope.plan_key === key &&
    scope.plan_version === base.planVersion &&
    scope.model === base.model &&
    scope.check_kind === base.checkKind &&
    scope.source === base.source &&
    Date.parse(scope.from) === Date.parse(base.from) &&
    Date.parse(scope.until) === Date.parse(base.until) &&
    scope.timezone === base.timezone &&
    scope.executor_version === base.executorVersion &&
    scope.check_version === base.checkVersion &&
    scope.sample_bank_version === base.sampleBankVersion &&
    scope.mapping_version === base.mappingVersion
  return same ? scope : bad()
}

function parseCoverage(value: unknown): ComparisonCoverage {
  const raw = dict(value)
  const excluded = dict(raw.excluded)
  const coverage: ComparisonCoverage = {
    complete: typeof raw.complete === 'boolean' ? raw.complete : bad(),
    candidate_rounds: count(raw.candidate_rounds),
    included_rounds: count(raw.included_rounds),
    excluded: {
      invalid_identity: count(excluded.invalid_identity),
      other_model: count(excluded.other_model),
      other_source: count(excluded.other_source),
      other_version: count(excluded.other_version),
      missing_check: count(excluded.missing_check),
      invalid_evidence: count(excluded.invalid_evidence),
    },
    maximum_rounds: count(raw.maximum_rounds),
    observed_at: instant(raw.observed_at),
  }
  // 覆盖不完整就意味着排行与汇总可能被截断：不展示一份不完整的对比。
  if (!coverage.complete) bad()
  const dropped = Object.values(coverage.excluded).reduce((sum, amount) => sum + amount, 0)
  // 候选轮 = 纳入 + 各类排除；对不上就不能当作可核对的覆盖说明。
  if (coverage.included_rounds + dropped !== coverage.candidate_rounds) bad()
  if (coverage.candidate_rounds > coverage.maximum_rounds) bad()
  return coverage
}

function parseThresholds(value: unknown): ComparisonThresholds {
  const raw = dict(value)
  const thresholds = {
    completed_rounds: count(raw.completed_rounds),
    timed_success_samples: count(raw.timed_success_samples),
  }
  return thresholds.completed_rounds > 0 && thresholds.timed_success_samples > 0 ? thresholds : bad()
}

function parseChannels(
  value: unknown,
  thresholds: ComparisonThresholds,
  scope: ComparisonScope,
): ComparisonChannel[] {
  if (!Array.isArray(value) || value.length > COMPARISON_MAX_CHANNELS) bad()
  const expectedDates = windowDates(scope.from, scope.until, scope.timezone)
  const seen = new Set<string | null>()
  return value.map((entry) => {
    const raw = dict(entry)
    const id = nullableText(raw.channel_id)
    if (seen.has(id)) bad()
    seen.add(id)
    if (!Array.isArray(raw.daily) || raw.daily.length !== expectedDates.length) bad()
    const daily = (raw.daily as unknown[]).map((day, index) => {
      const item = dict(day)
      const date = typeof item.date === 'string' && DATE_PATTERN.test(item.date) ? item.date : bad()
      // 日期必须按窗口逐日补齐，缺一天就会让趋势断线被误读。
      if (date !== expectedDates[index]) bad()
      return { date, summary: parseMetrics(item.summary, thresholds) }
    })
    return {
      channel_id: id,
      channel_name: nullableText(raw.channel_name),
      summary: parseMetrics(raw.summary, thresholds),
      daily,
    }
  })
}

const RANKING_STATE: Record<keyof ComparisonRanking, 'pass_rate_state' | 'latency_state' | 'attempts_state'> = {
  pass_rate: 'pass_rate_state',
  p95_latency_ms: 'latency_state',
  attempted_samples: 'attempts_state',
}

function parseRanking(value: unknown, channels: ComparisonChannel[]): ComparisonRanking {
  const raw = dict(value)
  const known = new Map(channels.flatMap((channel) => (channel.channel_id === null ? [] : [[channel.channel_id, channel] as const])))
  const list = (entry: unknown, metric: keyof ComparisonRanking): string[] => {
    if (!Array.isArray(entry)) bad()
    const ids = (entry as unknown[]).map(text)
    // 排行只含已知渠道且不重复；未知归属永远不参加排行；
    // 每个渠道在该指标上必须是 ready，低样本或缺测的记录不得进入榜单。
    if (new Set(ids).size !== ids.length) bad()
    for (const id of ids) {
      const channel = known.get(id)
      if (!channel || channel.summary[RANKING_STATE[metric]] !== 'ready') bad()
    }
    return ids
  }
  return {
    pass_rate: list(raw.pass_rate, 'pass_rate'),
    p95_latency_ms: list(raw.p95_latency_ms, 'p95_latency_ms'),
    attempted_samples: list(raw.attempted_samples, 'attempted_samples'),
  }
}

function parseSelection(value: unknown, drill: ComparisonDrillRequest): ComparisonSelection {
  const raw = dict(value)
  const selection: ComparisonSelection = {
    channel_id: nullableText(raw.channel_id),
    unknown_channel: typeof raw.unknown_channel === 'boolean' ? raw.unknown_channel : bad(),
    date: raw.date === null ? null : typeof raw.date === 'string' && DATE_PATTERN.test(raw.date) ? raw.date : bad(),
  }
  const same =
    selection.channel_id === drill.channelId &&
    selection.unknown_channel === drill.unknownChannel &&
    selection.date === drill.date
  return same ? selection : bad()
}

function selecting(selection: ComparisonSelection): boolean {
  return selection.channel_id !== null || selection.unknown_channel || selection.date !== null
}

function inSelection(channelId: string | null, selection: ComparisonSelection): boolean {
  if (selection.channel_id !== null) return channelId === selection.channel_id
  if (selection.unknown_channel) return channelId === null
  return true
}

function groupKey(channelId: string | null, groupId: string | null): string {
  return `${channelId ?? ''}\u0000${channelId === null ? 'unknown' : 'known'}\u0000${groupId ?? ''}`
}

/**
 * 分组汇总只描述当前选中的渠道与日期：没有选择就没有分组；
 * 每个分组必须属于所选精确渠道（或目录里的某个渠道），且各分组轮次之和等于渠道汇总在所选范围的轮次。
 */
function parseGroups(
  value: unknown,
  thresholds: ComparisonThresholds,
  selection: ComparisonSelection,
  channels: ComparisonChannel[],
): ComparisonGroup[] {
  if (!Array.isArray(value) || value.length > COMPARISON_MAX_CHANNELS) bad()
  const groups = value.map((entry): ComparisonGroup => {
    const raw = dict(entry)
    return {
      channel_id: nullableText(raw.channel_id),
      group_id: nullableText(raw.group_id),
      group_name: nullableText(raw.group_name),
      summary: parseMetrics(raw.summary, thresholds),
    }
  })
  if (!selecting(selection)) return groups.length === 0 ? groups : bad()

  const listed = new Set(channels.map((channel) => channel.channel_id))
  const seen = new Set<string>()
  for (const group of groups) {
    const key = groupKey(group.channel_id, group.group_id)
    if (seen.has(key) || group.summary.rounds < 1) bad()
    seen.add(key)
    if (!listed.has(group.channel_id) || !inSelection(group.channel_id, selection)) bad()
  }
  for (const channel of channels) {
    if (!inSelection(channel.channel_id, selection)) continue
    const expected =
      selection.date === null
        ? channel.summary.rounds
        : (channel.daily.find((day) => day.date === selection.date)?.summary.rounds ?? 0)
    const actual = groups
      .filter((group) => group.channel_id === channel.channel_id)
      .reduce((sum, group) => sum + group.summary.rounds, 0)
    if (actual !== expected) bad()
  }
  return groups
}

function parseEvidenceItem(
  value: unknown,
  scope: ComparisonScope,
  selection: ComparisonSelection,
  thresholds: ComparisonThresholds,
  groupKeys: ReadonlySet<string>,
): ComparisonEvidenceItem {
  const raw = dict(value)
  const id = count(raw.id)
  const round = count(raw.round)
  if (id < 1 || round < 1) bad()
  const binding = parseModelBinding(raw.binding)
  const date = typeof raw.date === 'string' && DATE_PATTERN.test(raw.date) ? raw.date : bad()
  const item: ComparisonEvidenceItem = {
    id,
    job_id: text(raw.job_id),
    line_id: text(raw.line_id),
    round,
    channel_id: nullableText(raw.channel_id),
    group_id: nullableText(raw.group_id),
    recorded_at: instant(raw.recorded_at),
    date,
    binding,
    outcome: oneOf(raw.outcome, OUTCOMES),
    reason: reason(raw.reason),
    summary: parseMetrics(raw.summary, thresholds),
    evidence: parseRoundEvidence(raw.evidence),
  }
  const evidence = item.evidence
  // 条目、条目绑定与证据内的绑定必须是同一条线路、同一分组、同一模型与映射版本。
  if (
    binding.line_id !== item.line_id ||
    (item.group_id !== null && binding.group_id !== item.group_id) ||
    binding.line_id !== evidence.binding.line_id ||
    binding.group_id !== evidence.binding.group_id ||
    binding.request_model !== evidence.binding.request_model ||
    binding.expected_model !== evidence.binding.expected_model ||
    binding.mapping_version !== evidence.binding.mapping_version
  ) {
    bad()
  }
  if (binding.expected_model !== scope.model || binding.mapping_version !== scope.mapping_version) bad()
  if (item.summary.rounds !== 1 || item.summary[item.outcome] !== 1) bad()
  // 逐轮明细必须落在所选渠道与日期内，并属于响应里的某个分组汇总，否则下钻与汇总对不上。
  if (!selecting(selection) || !inSelection(item.channel_id, selection)) bad()
  if (selection.date !== null && item.date !== selection.date) bad()
  if (!groupKeys.has(groupKey(item.channel_id, item.group_id))) bad()
  // 记录时间在窗口内（左闭右开），日期就是它在所选时区的自然日。
  const recorded = Date.parse(item.recorded_at)
  if (recorded < Date.parse(scope.from) || recorded >= Date.parse(scope.until)) bad()
  if (localDate(recorded, scope.timezone) !== item.date) bad()
  if (
    evidence.source !== scope.source ||
    evidence.executor_version !== scope.executor_version ||
    evidence.plan_key !== scope.plan_key ||
    evidence.plan_version !== String(scope.plan_version) ||
    evidence.round !== item.round
  ) {
    bad()
  }
  const checks = evidence.checks.filter((check) => check.kind === scope.check_kind)
  const check = checks[0]
  if (
    checks.length !== 1 ||
    !check ||
    check.check_version !== scope.check_version ||
    check.sample_bank_version !== scope.sample_bank_version ||
    check.outcome !== item.outcome ||
    check.reason !== item.reason ||
    item.summary.attempted_samples !== check.statistics.attempted
  ) {
    bad()
  }
  return item
}

function parseEvidence(
  value: unknown,
  scope: ComparisonScope,
  selection: ComparisonSelection,
  thresholds: ComparisonThresholds,
  drill: ComparisonDrillRequest,
  groups: ComparisonGroup[],
): ComparisonEvidencePage {
  const raw = dict(value)
  if (!Array.isArray(raw.items)) bad()
  const groupKeys = new Set(groups.map((group) => groupKey(group.channel_id, group.group_id)))
  const items = (raw.items as unknown[]).map((entry) => parseEvidenceItem(entry, scope, selection, thresholds, groupKeys))
  const page: ComparisonEvidencePage = {
    items,
    total: count(raw.total),
    returned: count(raw.returned),
    limit: count(raw.limit),
    has_more: typeof raw.has_more === 'boolean' ? raw.has_more : bad(),
    next_after: nullableCount(raw.next_after),
  }
  const floor = drill.after ?? 0
  const ascending = items.every((item, index) => item.id > floor && (index === 0 || item.id > items[index - 1]!.id))
  // 逐轮明细总数就是所选范围内各分组轮次之和。
  const selectedRounds = groups.reduce((sum, group) => sum + group.summary.rounds, 0)
  if (
    !ascending ||
    page.returned !== items.length ||
    page.limit !== drill.limit ||
    items.length > page.limit ||
    page.total !== selectedRounds ||
    page.total < items.length ||
    page.has_more !== (page.next_after !== null) ||
    (page.has_more && page.next_after !== items[items.length - 1]?.id)
  ) {
    bad()
  }
  return page
}

/** 严格解析并核对响应；任何一处不自洽都抛 invalid_response。 */
export function parseChannelComparison(
  value: unknown,
  key: string,
  base: ComparisonBase,
  drill: ComparisonDrillRequest,
): ChannelComparison {
  const raw = dict(value)
  if (raw.contract_version !== COMPARISON_CONTRACT_VERSION) bad()
  const scope = parseScope(raw.scope, key, base)
  const thresholds = parseThresholds(raw.thresholds)
  const coverage = parseCoverage(raw.coverage)
  const channels = parseChannels(raw.channels, thresholds, scope)
  const ranking = parseRanking(raw.ranking, channels)
  const selection = parseSelection(raw.selection, drill)
  // 纳入轮次就是各渠道汇总轮次之和；对不上说明汇总被截断或重复计数。
  if (channels.reduce((sum, channel) => sum + channel.summary.rounds, 0) !== coverage.included_rounds) bad()
  const groups = parseGroups(raw.groups, thresholds, selection, channels)
  const evidence = parseEvidence(raw.evidence, scope, selection, thresholds, drill, groups)
  return {
    contract_version: COMPARISON_CONTRACT_VERSION,
    scope,
    coverage,
    thresholds,
    channels,
    ranking,
    selection,
    groups,
    evidence,
  }
}

function kindForStatus(status: number): QualityErrorKind {
  if (status === 401) return 'unauthorized'
  if (status === 403) return 'forbidden'
  if (status === 404) return 'not_found'
  if (status === 409) return 'conflict'
  if (status === 400 || status === 422) return 'invalid'
  if (status === 503) return 'unavailable'
  return 'failed'
}

/** 只含合同允许的 query；可选项只在指定时才出现。 */
export function buildComparisonQuery(base: ComparisonBase, drill: ComparisonDrillRequest): string {
  const search = new URLSearchParams()
  search.set('plan_version', String(base.planVersion))
  search.set('model', base.model)
  search.set('check_kind', base.checkKind)
  search.set('source', base.source)
  search.set('from', base.from)
  search.set('until', base.until)
  search.set('timezone', base.timezone)
  search.set('executor_version', base.executorVersion)
  search.set('check_version', base.checkVersion)
  search.set('sample_bank_version', base.sampleBankVersion)
  search.set('mapping_version', base.mappingVersion)
  if (drill.channelId !== null) search.set('channel_id', drill.channelId)
  if (drill.unknownChannel) search.set('unknown_channel', 'true')
  if (drill.date !== null) search.set('date', drill.date)
  if (drill.after !== null) search.set('after', String(drill.after))
  search.set('limit', String(drill.limit))
  return `?${search.toString()}`
}

/** 请求前的本地拒绝：与服务端约束一致，非法组合不发请求。 */
function requestError(base: ComparisonBase, drill: ComparisonDrillRequest): boolean {
  const span = Date.parse(base.until) - Date.parse(base.from)
  return (
    !Number.isSafeInteger(base.planVersion) ||
    base.planVersion < 1 ||
    Number.isNaN(span) ||
    span <= 0 ||
    span > 31 * 86_400_000 ||
    (drill.channelId !== null && (!isValidSiteId(drill.channelId) || drill.unknownChannel)) ||
    (drill.date !== null && !DATE_PATTERN.test(drill.date)) ||
    (drill.after !== null && (!Number.isSafeInteger(drill.after) || drill.after < 0)) ||
    !Number.isInteger(drill.limit) ||
    drill.limit < 1 ||
    drill.limit > COMPARISON_MAX_LIMIT
  )
}

export async function fetchChannelComparison(
  key: string,
  base: ComparisonBase,
  drill: ComparisonDrillRequest,
  options: QualityRequestOptions = {},
): Promise<ChannelComparison> {
  if (requestError(base, drill)) throw new QualityApiError('invalid')
  let response
  try {
    response = await sendProtected(
      `${QUALITY_BASE}/plans/${encodeURIComponent(key)}/channel-comparison${buildComparisonQuery(base, drill)}`,
      {
        signal: options.signal,
        timeoutMs: options.timeoutMs ?? COMPARISON_TIMEOUT_MS,
        fetchImpl: options.fetchImpl,
      },
    )
  } catch (error) {
    if (error instanceof TransportError) throw new QualityApiError(error.failure)
    throw new QualityApiError('network')
  }
  if (!response.ok) {
    // 403 只给固定文案，不回显服务端正文。
    const message = response.status === 403 ? undefined : readErrorMessage(response.text)
    throw new QualityApiError(kindForStatus(response.status), response.status, message)
  }
  let body: unknown
  try {
    body = JSON.parse(response.text)
  } catch {
    throw new QualityApiError('invalid_response', response.status)
  }
  return parseChannelComparison(body, key, base, drill)
}

/** 供组合式函数注入；测试用同样形状的桩替换。 */
export interface ComparisonApi {
  fetchChannelComparison: typeof fetchChannelComparison
}

export const comparisonApi: ComparisonApi = { fetchChannelComparison }
