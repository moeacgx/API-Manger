import { QualityApiError } from '@/api/quality'
import { COMPARISON_MAX_ROUNDS } from '@/api/quality-comparison'
import { describeQualityError, type QualityErrorCopy } from './quality-error'

// 渠道对比的错误说明：沿用质量页的措辞，但 403 与 422 在这里有更具体的含义。

export function describeComparisonError(error: unknown): QualityErrorCopy {
  if (error instanceof QualityApiError) {
    switch (error.kind) {
      case 'forbidden':
        return {
          title: '读取授权已撤销或不足',
          detail:
            '服务端每次读取都会重新核验权限。当前账号对这个方案版本的全部实例没有读取授权，此前读到的对比数据已清除，不会继续显示。请联系管理员恢复授权后再刷新。',
        }
      case 'invalid':
        return {
          title: '对比范围无效或超出上限',
          detail:
            error.message?.trim() ||
            `时间窗口最长 31 天，且窗口内候选轮次不能超过 ${COMPARISON_MAX_ROUNDS} 轮。请缩短时间窗口，或检查口径与选择后重试；服务端不会把截断的结果当成完整排行。`,
        }
      case 'not_found':
        return {
          title: '方案版本不存在',
          detail: '这个方案版本可能已被取代或不存在。请回到方案列表重新选择后再对比。',
        }
      case 'invalid_response':
        return {
          title: '后端返回的对比结果无法核对',
          detail:
            '响应与请求的口径、计数或状态对不上，已拒绝展示，避免读到一份无法复算的数字。请确认管理端与后端版本匹配。',
        }
      case 'unavailable':
        return {
          title: '质量服务暂不可用',
          detail: '服务端暂时无法完成这次读取，已有内容保持不变。可以稍后重试。',
        }
      default:
        return describeQualityError(error)
    }
  }
  return describeQualityError(error)
}
