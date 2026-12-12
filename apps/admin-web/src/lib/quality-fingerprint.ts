import type { CheckEvidence, ModelBinding, VisibleEvidenceItem } from '@/api/quality'

// 指纹证据附录：只在后端固定白名单（presentation::evidence 的 statistics.fingerprint）
// 与当前可见证据逐项一致时才识别。任何缺项、多余字段、版本或样本不一致都返回 null，
// 受影响的测项照常显示状态，只是不出现排名；旧 DTO 没有附录时保持原行为。

export const FINGERPRINT_CHECK_VERSION = 'lmfpd-strict-three-59ce13d-v1'
export const FINGERPRINT_CHALLENGE_VERSION = 'lmfpd-challenge-59ce13d-v1'

const SAMPLE_PREFIX = 'ModelAuthenticity-'
const HEX64 = /^[0-9a-f]{64}$/
const SAFE_ID = new RegExp('^[-A-Za-z0-9_./:]{1,128}$')
const BINDING_KEYS = ['line_id', 'group_id', 'request_model', 'expected_model', 'mapping_version'] as const
const FINGERPRINT_KEYS = [
  'binding',
  'outcome',
  'reason',
  'detector_version',
  'challenge_version',
  'reference_version',
  'reference_bank_sha256',
  'reference_detector_sha256',
  'candidates',
  'used_samples',
  'sample_ids',
] as const
const CANDIDATE_KEYS = ['model', 'rank', 'score', 'probability'] as const

export interface FingerprintSample {
  id: string
  /** 该样本在本测项 samples 里的 1 起始序号。 */
  position: number
  responseSha256: string | null
}

export interface FingerprintView {
  detectorVersion: string
  challengeVersion: string
  referenceVersion: string
  referenceBankSha256: string
  referenceDetectorSha256: string
  expectedModel: string
  rank: number
  score: number
  probability: number | null
  samples: FingerprintSample[]
}

type Dict = Record<string, unknown>

function isDict(value: unknown): value is Dict {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function hasExactKeys(value: Dict, keys: readonly string[]): boolean {
  const own = Object.keys(value)
  return own.length === keys.length && keys.every((key) => Object.prototype.hasOwnProperty.call(value, key))
}

function isHex64(value: unknown): value is string {
  return typeof value === 'string' && HEX64.test(value)
}

function isSampleId(value: unknown): value is string {
  return typeof value === 'string' && value.startsWith(SAMPLE_PREFIX) && HEX64.test(value.slice(SAMPLE_PREFIX.length))
}

function sameBinding(raw: unknown, expected: ModelBinding): boolean {
  if (!isDict(raw) || !hasExactKeys(raw, BINDING_KEYS)) return false
  return BINDING_KEYS.every((key) => typeof raw[key] === 'string' && raw[key] === expected[key])
}

/**
 * 读取并校验一个 model_authenticity 测项的指纹附录。
 * 只认当前授权真实试测（authorized_trial）；协议夹具、模拟、隐藏行都不显示排名。
 */
export function readFingerprint(item: VisibleEvidenceItem, check: CheckEvidence): FingerprintView | null {
  const evidence = item.evidence
  const snapshot = item.snapshot
  if (!evidence || !snapshot) return null
  if (item.source !== 'authorized_trial' || evidence.source !== 'authorized_trial') return null
  if (snapshot.source !== 'authorized_trial' || evidence.round !== item.round) return null
  if (!sameBinding(evidence.binding, snapshot.binding)) return null
  if (check.kind !== 'model_authenticity') return null
  if (check.outcome !== 'insufficient_evidence' || check.reason !== 'ranked_candidates_only') return null

  const stats: unknown = check.statistics
  if (!isDict(stats)) return null
  const raw = stats.fingerprint
  if (!isDict(raw) || !hasExactKeys(raw, FINGERPRINT_KEYS)) return null

  const binding = snapshot.binding
  if (!sameBinding(raw.binding, binding)) return null
  if (raw.outcome !== 'insufficient_evidence' || raw.reason !== 'ranked_candidates_only') return null
  if (raw.detector_version !== FINGERPRINT_CHECK_VERSION || raw.detector_version !== check.check_version) return null
  if (raw.challenge_version !== FINGERPRINT_CHALLENGE_VERSION) return null
  const reference = raw.reference_version
  if (typeof reference !== 'string' || !SAFE_ID.test(reference) || reference !== check.sample_bank_version) return null
  const bank = raw.reference_bank_sha256
  const detector = raw.reference_detector_sha256
  if (!isHex64(bank) || !isHex64(detector)) return null
  if (raw.used_samples !== 3) return null

  const ids = raw.sample_ids
  if (!Array.isArray(ids) || ids.length !== 3 || !ids.every(isSampleId)) return null
  if (new Set<string>(ids).size !== 3) return null
  if (!Array.isArray(check.samples)) return null
  const samples: FingerprintSample[] = []
  for (const id of ids as string[]) {
    // 每个样本号必须恰好对应本轮一条实际发出请求的样本。
    const matches = check.samples.filter((sample) => sample.sample_id === id && sample.request_attempted === true)
    const only = matches[0]
    if (matches.length !== 1 || !only) return null
    samples.push({ id, position: check.samples.indexOf(only) + 1, responseSha256: only.response_sha256 ?? null })
  }

  const candidates = raw.candidates
  if (!Array.isArray(candidates) || candidates.length !== 1) return null
  const candidate: unknown = candidates[0]
  if (!isDict(candidate) || !hasExactKeys(candidate, CANDIDATE_KEYS)) return null
  const { model, rank, score, probability } = candidate
  if (model !== binding.expected_model) return null
  if (typeof rank !== 'number' || !Number.isInteger(rank) || rank < 1 || rank > 64) return null
  if (typeof score !== 'number' || !Number.isFinite(score)) return null
  if (probability !== null) {
    if (typeof probability !== 'number' || !Number.isFinite(probability) || probability < 0 || probability > 1) return null
  }

  return {
    detectorVersion: FINGERPRINT_CHECK_VERSION,
    challengeVersion: FINGERPRINT_CHALLENGE_VERSION,
    referenceVersion: reference,
    referenceBankSha256: bank,
    referenceDetectorSha256: detector,
    expectedModel: binding.expected_model,
    rank,
    score,
    probability,
    samples,
  }
}

/** 分值只做定量展示：保留 6 位有效数字，不补零也不换算成百分比。 */
export function formatFingerprintScore(score: number): string {
  return String(Number(score.toPrecision(6)))
}

/** 概率是检测器的原始数值，不是准确率；只换算成便于阅读的百分数。 */
export function formatFingerprintProbability(probability: number | null): string {
  return probability === null ? '—' : `${Number((probability * 100).toPrecision(4))}%`
}
