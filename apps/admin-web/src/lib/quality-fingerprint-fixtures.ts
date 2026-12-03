import type { VisibleEvidenceItem } from '@/api/quality'
import { FINGERPRINT_CHALLENGE_VERSION, FINGERPRINT_CHECK_VERSION } from './quality-fingerprint'

// 指纹附录测试夹具：只给测试复用，不是测试文件，不会被单独执行。

// eslint-disable-next-line @typescript-eslint/no-explicit-any
type Draft = any

export function hex(n: number): string {
  return n.toString(16).padStart(64, '0')
}

export function sampleId(n: number): string {
  return `ModelAuthenticity-${hex(n)}`
}

export function fingerprintItem(mutate?: (draft: Draft) => void): VisibleEvidenceItem {
  const binding = {
    line_id: 'l1',
    group_id: 'g1',
    request_model: 'alias',
    expected_model: 'canonical',
    mapping_version: '1',
  }
  const ids = [1, 2, 3].map(sampleId)
  const draft: Draft = {
    id: 7,
    job_id: 'j1',
    line_id: 'l1',
    round: 2,
    source: 'authorized_trial',
    outcome: 'insufficient_evidence',
    snapshot: {
      binding: { ...binding },
      source: 'authorized_trial',
      registration_version: 3,
      expires_at: '2026-12-31T00:00:00Z',
    },
    evidence: {
      binding: { ...binding },
      source: 'authorized_trial',
      executor_version: 'exec-1',
      plan_key: 'p1',
      plan_version: '2',
      round: 2,
      started_at_ms: 1,
      ended_at_ms: 2,
      duration_ms: 1,
      maximum_duration_ms: 10000,
      outcome: 'insufficient_evidence',
      checks: [
        {
          kind: 'model_authenticity',
          check_version: FINGERPRINT_CHECK_VERSION,
          sample_bank_version: 'bank-v1',
          required: true,
          outcome: 'insufficient_evidence',
          reason: 'ranked_candidates_only',
          samples: ids.map((id, index) => ({
            sample_id: id,
            started_at_ms: 1,
            ended_at_ms: 2,
            latency_ms: 100,
            request_attempted: true,
            request_started_at_ms: 1,
            request_ended_at_ms: 2,
            outcome: 'passed',
            reason: 'measured',
            http_status: 200,
            response_sha256: hex(100 + index),
            cached_tokens: null,
            prompt_tokens: 12,
            score: null,
          })),
          statistics: {
            attempted: 3,
            successful: 3,
            cache_fields_present: 0,
            cache_hits: 0,
            minimum_latency_ms: 100,
            maximum_latency_ms: 100,
            observation_ms: 500,
            fingerprint: {
              binding: { ...binding },
              outcome: 'insufficient_evidence',
              reason: 'ranked_candidates_only',
              detector_version: FINGERPRINT_CHECK_VERSION,
              challenge_version: FINGERPRINT_CHALLENGE_VERSION,
              reference_version: 'bank-v1',
              reference_bank_sha256: 'a'.repeat(64),
              reference_detector_sha256: 'b'.repeat(64),
              candidates: [{ model: 'canonical', rank: 2, score: 0.123456789, probability: null }],
              used_samples: 3,
              sample_ids: ids,
            },
          },
        },
      ],
      requests_used: 3,
      qualifies_for_intake: false,
    },
    recorded_at: '2026-12-01T10:00:00Z',
  }
  mutate?.(draft)
  return draft as VisibleEvidenceItem
}
