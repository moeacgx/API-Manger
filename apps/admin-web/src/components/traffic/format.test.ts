import { describe, expect, it } from 'vitest'
import { TrafficApiError } from '@/api/traffic'
import {
  formatBackfillStatus,
  formatCount,
  formatCoverage,
  formatLatency,
  formatMoment,
  formatReason,
  formatState,
  describeTrafficError,
  formatWindow,
  isRejectedTrafficError,
  isRetryableTrafficError,
  metricNote,
} from './format'

describe('流量历史展示格式', () => {
  it('缺失值显示为“缺失”，零仍然是零', () => {
    expect(formatCount(null)).toBe('缺失')
    expect(formatCount(undefined)).toBe('缺失')
    expect(formatCount(0)).toBe('0')
    expect(formatCount(1234)).toBe('1,234')
  })

  it('覆盖率用样本与分母表示，不补零也不除零', () => {
    expect(formatCoverage(7, 8)).toBe('7 / 8')
    expect(formatCoverage(0, 0)).toBe('0 / 0')
    expect(formatCoverage(null, 8)).toBe('缺失')
    expect(formatCoverage(3, null)).toBe('3 / 缺失')
  })

  it('延迟需要样本才显示均值；零样本不冒充 0 毫秒', () => {
    expect(formatLatency(420.5, 9)).toBe('420.5 ms')
    expect(formatLatency(900, 1)).toBe('900 ms')
    expect(formatLatency(null, 0)).toBe('缺失（无样本）')
    expect(formatLatency(null, 9)).toBe('缺失')
  })

  it('时间按本地时区显示，窗口给出起止与时长', () => {
    const start = Date.UTC(2026, 11, 2, 9, 0, 0) / 1000
    const end = Date.UTC(2026, 11, 2, 10, 0, 0) / 1000
    expect(formatMoment(start)).not.toBe('缺失')
    const label = formatWindow(start, end)
    expect(label).toContain('—')
    expect(label).toContain('1 小时')
    expect(formatWindow(1_700_000_000 + 30, 1_700_000_000)).toBe('缺失')
  })

  it('状态与原因都有固定的中文标签', () => {
    expect(formatState('NeverObserved')).toBe('从未观测')
    expect(formatState('NoMatchingRow')).toBe('空源站行')
    expect(formatState('NoSamples')).toBe('零尝试')
    expect(formatState('Observed')).toBe('已观测')
    expect(formatState('Stale')).toBe('已过期')
    expect(formatState('Expired')).toBe('超出保留期')
    expect(formatState('EndOfPage')).toBe('已到末页')
    expect(formatReason('NonAtomicAggregates')).toBe('聚合非原子')
    expect(formatReason('UnknownFutureReason')).toBe('未知原因')
    expect(formatBackfillStatus('running')).toBe('回填中')
  })

  it('指标说明区分“没有指标行”和“明确零尝试”', () => {
    expect(metricNote(null, 'NoMatchingRow')).toContain('没有指标行')
    expect(metricNote(null, 'NoMatchingRow')).toContain('不能当作零流量')
    expect(metricNote(null, 'NoSamples')).toContain('明确记录')
    expect(metricNote(null, 'Stale')).toContain('保留原数')
    expect(metricNote(null, 'Observed')).toContain('没有可展示的指标')
    expect(metricNote({ attempts: 0 }, 'Observed')).toBe('')
  })

  it('后端 422 拒绝与本地校验、瞬时失败分开，且不提供同一游标重试', () => {
    const rejected = new TrafficApiError('rejected', 422, 'invalid_query')
    expect(isRejectedTrafficError(rejected)).toBe(true)
    expect(isRetryableTrafficError(rejected)).toBe(false)
    expect(describeTrafficError(rejected).title).toBe('分页位置不可用')
    expect(describeTrafficError(rejected).detail).toContain('不能继续使用')
    expect(describeTrafficError(rejected).detail).toContain('不能据此判断授权已被撤销')

    const local = new TrafficApiError('invalid')
    expect(isRejectedTrafficError(local)).toBe(false)
    expect(describeTrafficError(local).title).toBe('请求在发出前被拒绝')

    const transient = new TrafficApiError('unavailable', 503, 'traffic_history_unavailable')
    expect(isRejectedTrafficError(transient)).toBe(false)
    expect(isRetryableTrafficError(transient)).toBe(true)
    expect(describeTrafficError(transient).title).toBe('流量历史暂时不可用')
  })
})
