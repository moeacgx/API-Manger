import { describe, expect, it } from 'vitest'
import type { FetchOperation, SourceReceipt } from '@/api/sources'
import {
  FETCH_STATES,
  UNKNOWN_FETCH_STATES,
  decodeFetchOperation,
} from './source-fetch-operation'

const expected = { sourceId: 'approved_origin', operationId: 'refresh_20261207_01' }

function receipt(over: Partial<SourceReceipt> = {}): SourceReceipt {
  return {
    source_id: 'approved_origin',
    operation_id: 'refresh_20261207_01',
    status: 'success',
    captured_at: '2026-12-07T01:00:05Z',
    source_kind: 'original_new_api',
    permission: 'approved_export',
    permission_reference: 'grant-1',
    acquisition: 'server_fetch',
    snapshots: [{ site_id: 's1', snapshot_id: 'n1', review_required: false }],
    ...over,
  }
}

function operation(over: Partial<FetchOperation> = {}): FetchOperation {
  return {
    source_id: 'approved_origin',
    operation_id: 'refresh_20261207_01',
    state: 'unknown',
    failure_code: null,
    receipt: null,
    version: 2,
    started_at: '2026-12-07T01:00:00Z',
    finished_at: null,
    ...over,
  }
}

function decode(over: Partial<FetchOperation> = {}) {
  return decodeFetchOperation(operation(over), expected)
}

describe('固定刷新操作解码', () => {
  it('合法状态集合与未知集合固定', () => {
    expect(FETCH_STATES).toEqual([
      'reserved',
      'unknown',
      'succeeded',
      'failed',
      'disabled',
      'missing_permission',
      'rate_limited',
      'blocked_unknown',
    ])
    expect(UNKNOWN_FETCH_STATES).toEqual(['reserved', 'unknown', 'blocked_unknown'])
  })

  it.each(['reserved', 'unknown'] as const)('接受未结束的 %s，保留未知语义', (state) => {
    const result = decode({ state })
    expect(result.ok).toBe(true)
    if (result.ok) expect(result.operation.state).toBe(state)
  })

  it('blocked_unknown 有结束时间仍接受，并保留未知语义', () => {
    const result = decode({
      state: 'blocked_unknown',
      failure_code: 'unknown',
      finished_at: '2026-12-07T01:00:05Z',
    })
    expect(result.ok).toBe(true)
    if (result.ok) expect(result.operation.state).toBe('blocked_unknown')
  })

  it('接受带同身份成功回执的 succeeded', () => {
    const result = decode({
      state: 'succeeded',
      receipt: receipt(),
      finished_at: '2026-12-07T01:00:05Z',
      version: 3,
    })
    expect(result.ok).toBe(true)
    if (result.ok) {
      expect(result.operation.state).toBe('succeeded')
      expect(result.operation.receipt?.operation_id).toBe('refresh_20261207_01')
    }
  })

  it.each([
    ['来源串线', { source_id: 'other_source' }],
    ['操作串线', { operation_id: 'refresh_other' }],
  ])('%s：拒绝', (_label, over) => {
    const result = decode(over)
    expect(result.ok).toBe(false)
  })

  it.each([null, [], 'operation', 1])('非对象 %j：拒绝', (raw) => {
    expect(decodeFetchOperation(raw, expected).ok).toBe(false)
  })

  it('未知状态：拒绝', () => {
    expect(decode({ state: 'done' as never }).ok).toBe(false)
  })

  it('无效的期望来源或操作号：拒绝', () => {
    expect(
      decodeFetchOperation(operation(), { sourceId: 'approved_origin', operationId: 'Bad' }).ok,
    ).toBe(false)
    expect(
      decodeFetchOperation(operation(), { sourceId: 'Bad Source', operationId: 'refresh_1' }).ok,
    ).toBe(false)
  })

  it.each([
    ['成功带失败码', { state: 'succeeded' as const, receipt: receipt(), finished_at: '2026-12-07T01:00:05Z', failure_code: 'network' }],
    ['未结束带失败码', { failure_code: 'network' }],
    ['终态没有失败码', { state: 'failed' as const, finished_at: '2026-12-07T01:00:05Z', failure_code: null }],
    ['失败码超长', { state: 'failed' as const, finished_at: '2026-12-07T01:00:05Z', failure_code: 'x'.repeat(33) }],
    ['失败码形态非法', { state: 'failed' as const, finished_at: '2026-12-07T01:00:05Z', failure_code: 'Has Space' }],
  ])('%s：拒绝', (_label, over) => {
    expect(decode(over).ok).toBe(false)
  })

  it.each([0, -1, 1.5, '2', Number.MAX_SAFE_INTEGER + 1])('版本 %j：拒绝', (version) => {
    expect(decode({ version: version as never }).ok).toBe(false)
  })

  it.each(['yesterday', '2026-13-01T00:00:00Z', '2026-12-07T01:00:00'])(
    '开始时间 %s：拒绝',
    (started_at) => {
      expect(decode({ started_at }).ok).toBe(false)
    },
  )

  it('结束时间与状态必须一致', () => {
    expect(decode({ state: 'reserved', finished_at: '2026-12-07T01:00:05Z' }).ok).toBe(false)
    expect(decode({ state: 'rate_limited', failure_code: 'rate_limited' }).ok).toBe(false)
    expect(decode({ state: 'rate_limited', failure_code: 'rate_limited', finished_at: 'x' }).ok).toBe(false)
  })

  it('成功必须带同身份成功回执', () => {
    expect(decode({ state: 'succeeded', finished_at: '2026-12-07T01:00:05Z' }).ok).toBe(false)
    expect(
      decode({
        state: 'succeeded',
        finished_at: '2026-12-07T01:00:05Z',
        receipt: receipt({ status: 'failed', snapshots: [] }),
      }).ok,
    ).toBe(false)
  })

  it.each([
    ['回执串到别的来源', { source_id: 'other_source' }],
    ['回执串到别的操作', { operation_id: 'refresh_other' }],
    ['回执是管理员类型', { source_kind: 'administrator' }],
    ['回执是管理员导入', { acquisition: 'administrator_import' }],
  ] as const)('success 回执%s：拒绝', (_label, over) => {
    const result = decode({
      state: 'succeeded',
      finished_at: '2026-12-07T01:00:05Z',
      receipt: receipt(over as Partial<SourceReceipt>),
    })
    expect(result.ok).toBe(false)
  })

  it.each(['reserved', 'blocked_unknown', 'disabled', 'missing_permission', 'rate_limited'] as const)(
    '%s 不应携带回执',
    (state) => {
      const terminal = !['reserved'].includes(state)
      const result = decode({
        state,
        failure_code: state === 'blocked_unknown' ? 'unknown' : state === 'reserved' ? null : state,
        finished_at: terminal ? '2026-12-07T01:00:05Z' : null,
        receipt: receipt(),
      })
      expect(result.ok).toBe(false)
    },
  )

  it('failed 可以带非成功回执，也可以没有回执', () => {
    const withReceipt = decode({
      state: 'failed',
      failure_code: 'network',
      finished_at: '2026-12-07T01:00:05Z',
      receipt: receipt({ status: 'failed', snapshots: [] }),
    })
    expect(withReceipt.ok).toBe(true)
    const without = decode({
      state: 'failed',
      failure_code: 'network',
      finished_at: '2026-12-07T01:00:05Z',
      receipt: null,
    })
    expect(without.ok).toBe(true)
  })

  it('外层 unknown 带同键成功回执：保留 unknown，回执只作展示', () => {
    const result = decode({ state: 'unknown', receipt: receipt() })
    expect(result.ok).toBe(true)
    if (result.ok) {
      expect(result.operation.state).toBe('unknown')
      expect(result.operation.receipt?.status).toBe('success')
      expect(result.operation.finished_at).toBeNull()
    }
  })

  it('错误原因不包含响应原文', () => {
    const result = decodeFetchOperation(
      { ...operation(), source_id: 'other_source', marker: 'SECRET_MARKER' },
      expected,
    )
    expect(result.ok).toBe(false)
    if (!result.ok) {
      expect(result.reason).not.toContain('SECRET_MARKER')
      expect(result.reason).not.toContain('other_source')
    }
  })
})
