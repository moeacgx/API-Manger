// 逐轮证据（RoundEvidence）的深度解码：字段、类型与范围都按质量 API 的既有 DTO
// （crates/quality 的 RoundEvidence / CheckEvidence / SampleEvidence / SampleStatistics）逐项校验。
//
// - 不用类型断言：输出是按字段重新构造的新对象，只含 DTO 登记过的字段；
//   服务端以后新增的附加字段（受限作品引用、指纹附录、并发等待等）不会进入界面。
// - 任何缺失、错型、越界或自相矛盾都以 invalid_response 拒绝；不猜测、不补默认值。
// - 只做结构与自洽校验；与口径、选择、分组的对照由调用方（quality-comparison）负责。

import type {
  CheckEvidence,
  CheckKind,
  EvidenceSample,
  ModelBinding,
  Outcome,
  RoundEvidence,
  SampleStatistics,
  Source,
} from './quality'
import { QualityApiError } from './quality'

export const ROUND_EVIDENCE_MAX_CHECKS = 7
export const ROUND_EVIDENCE_MAX_SAMPLES = 32

const U32_MAX = 4_294_967_295
const OUTCOMES: readonly Outcome[] = [
  'passed',
  'failed',
  'insufficient_evidence',
  'not_configured',
  'not_applicable',
  'budget_exhausted',
]
export const EVIDENCE_CHECK_KINDS: readonly CheckKind[] = [
  'availability',
  'model_authenticity',
  'veridrop',
  'candy',
  'cache_stability',
  'html_drawing',
  'image_generation',
]
const SOURCES: readonly Source[] = ['authorized_trial', 'protocol_fixture', 'simulation']
const REASON_PATTERN = /^[a-z][a-z0-9_]{0,79}$/
const SHA256_PATTERN = /^[0-9a-f]{64}$/

type Dict = Record<string, unknown>

function bad(): never {
  throw new QualityApiError('invalid_response')
}

function dict(value: unknown): Dict {
  return typeof value === 'object' && value !== null && !Array.isArray(value) ? (value as Dict) : bad()
}

function integer(value: unknown, max = Number.MAX_SAFE_INTEGER): number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0 && value <= max ? value : bad()
}

function nullableInteger(value: unknown, max = Number.MAX_SAFE_INTEGER): number | null {
  return value === null ? null : integer(value, max)
}

function text(value: unknown): string {
  return typeof value === 'string' && value.length > 0 && value.length <= 200 && !/[\u0000-\u001f\u007f]/.test(value)
    ? value
    : bad()
}

function flag(value: unknown): boolean {
  return typeof value === 'boolean' ? value : bad()
}

function oneOf<T extends string>(value: unknown, allowed: readonly T[]): T {
  return typeof value === 'string' && (allowed as readonly string[]).includes(value) ? (value as T) : bad()
}

function reason(value: unknown): string {
  return typeof value === 'string' && REASON_PATTERN.test(value) ? value : bad()
}

export function parseModelBinding(value: unknown): ModelBinding {
  const raw = dict(value)
  return {
    line_id: text(raw.line_id),
    group_id: text(raw.group_id),
    request_model: text(raw.request_model),
    expected_model: text(raw.expected_model),
    mapping_version: text(raw.mapping_version),
  }
}

function parseSample(value: unknown): EvidenceSample {
  const raw = dict(value)
  const sample: EvidenceSample = {
    sample_id: text(raw.sample_id),
    started_at_ms: integer(raw.started_at_ms),
    ended_at_ms: integer(raw.ended_at_ms),
    latency_ms: nullableInteger(raw.latency_ms),
    request_attempted: flag(raw.request_attempted),
    request_started_at_ms: nullableInteger(raw.request_started_at_ms),
    request_ended_at_ms: nullableInteger(raw.request_ended_at_ms),
    outcome: oneOf(raw.outcome, OUTCOMES),
    reason: reason(raw.reason),
    http_status: nullableInteger(raw.http_status, 599),
    response_sha256:
      raw.response_sha256 === null
        ? null
        : typeof raw.response_sha256 === 'string' && SHA256_PATTERN.test(raw.response_sha256)
          ? raw.response_sha256
          : bad(),
    cached_tokens: nullableInteger(raw.cached_tokens),
    prompt_tokens: nullableInteger(raw.prompt_tokens),
    score: nullableInteger(raw.score, 100),
  }
  if (sample.ended_at_ms < sample.started_at_ms) bad()
  if (sample.http_status !== null && sample.http_status < 100) bad()
  const { request_started_at_ms: began, request_ended_at_ms: ended } = sample
  if (began !== null && ended !== null && ended < began) bad()
  return sample
}

function parseStatistics(value: unknown, samples: readonly EvidenceSample[]): SampleStatistics {
  const raw = dict(value)
  const statistics: SampleStatistics = {
    attempted: integer(raw.attempted, U32_MAX),
    successful: integer(raw.successful, U32_MAX),
    cache_fields_present: integer(raw.cache_fields_present, U32_MAX),
    cache_hits: integer(raw.cache_hits, U32_MAX),
    minimum_latency_ms: nullableInteger(raw.minimum_latency_ms),
    maximum_latency_ms: nullableInteger(raw.maximum_latency_ms),
    observation_ms: integer(raw.observation_ms),
  }
  // 尝试数必须等于实际发出请求的样本数（与服务端汇总口径一致）。
  if (statistics.attempted !== samples.filter((sample) => sample.request_attempted).length) bad()
  if (statistics.successful > statistics.attempted) bad()
  if (statistics.cache_hits > statistics.cache_fields_present) bad()
  const { minimum_latency_ms: low, maximum_latency_ms: high } = statistics
  if (low !== null && high !== null && high < low) bad()
  return statistics
}

function parseCheck(value: unknown): CheckEvidence {
  const raw = dict(value)
  if (!Array.isArray(raw.samples) || raw.samples.length > ROUND_EVIDENCE_MAX_SAMPLES) bad()
  const samples = raw.samples.map(parseSample)
  if (new Set(samples.map((sample) => sample.sample_id)).size !== samples.length) bad()
  return {
    kind: oneOf(raw.kind, EVIDENCE_CHECK_KINDS),
    check_version: text(raw.check_version),
    sample_bank_version: text(raw.sample_bank_version),
    required: flag(raw.required),
    outcome: oneOf(raw.outcome, OUTCOMES),
    reason: reason(raw.reason),
    samples,
    statistics: parseStatistics(raw.statistics, samples),
  }
}

/** 严格解码一轮证据；失败抛 QualityApiError('invalid_response')。 */
export function parseRoundEvidence(value: unknown): RoundEvidence {
  const raw = dict(value)
  if (!Array.isArray(raw.checks) || raw.checks.length > ROUND_EVIDENCE_MAX_CHECKS) bad()
  const evidence: RoundEvidence = {
    binding: parseModelBinding(raw.binding),
    source: oneOf(raw.source, SOURCES),
    executor_version: text(raw.executor_version),
    plan_key: text(raw.plan_key),
    plan_version: text(raw.plan_version),
    round: integer(raw.round, U32_MAX),
    started_at_ms: integer(raw.started_at_ms),
    ended_at_ms: integer(raw.ended_at_ms),
    duration_ms: integer(raw.duration_ms),
    maximum_duration_ms: integer(raw.maximum_duration_ms),
    outcome: oneOf(raw.outcome, OUTCOMES),
    checks: raw.checks.map(parseCheck),
    requests_used: integer(raw.requests_used, U32_MAX),
    // 本片不签发入库资格：恒为 false，出现 true 说明不是这份合同的响应。
    qualifies_for_intake: raw.qualifies_for_intake === false ? false : bad(),
  }
  if (evidence.round < 1 || evidence.ended_at_ms < evidence.started_at_ms) bad()
  return evidence
}
