import { KnowledgeApiError, type Lesson, type RevisionReason, type RevisionStatus } from '@/api/knowledge-contract'
import type { Tone } from './format'

// 知识条目与版本历史的展示文案：只描述现象与下一步，不回显服务端原文；颜色只是辅助，状态始终有文字。
// 详情不可查看、未装配/暂不可用、版本漂移、权限不足分别说明，不互相替代。

export interface KnowledgeErrorCopy {
  title: string
  detail: string
  retryable: boolean
}

const COPY: Record<KnowledgeApiError['kind'], KnowledgeErrorCopy> = {
  unauthorized: {
    title: '登录已失效',
    detail: '服务端不再认可当前会话；知识条目与版本历史已清除。请重新登录后再试。',
    retryable: false,
  },
  forbidden: {
    title: '没有读取权限',
    detail: '会话仍然有效，但服务端拒绝了这次知识读取（实例、登记或披露许可不足）。已清除该范围的知识状态。',
    retryable: false,
  },
  context_changed: {
    title: '浏览边界已变化',
    detail: '版本头或浏览边界在读取期间发生变化，旧页已作废。请刷新条目列表或重新选择条目。',
    retryable: false,
  },
  invalid: {
    title: '请求或范围不被接受',
    detail: '选择的条目、游标或参数无效，旧页已作废。请刷新条目列表或重新选择条目。',
    retryable: false,
  },
  unavailable: {
    title: '知识服务暂不可用',
    detail: '知识服务或数据库暂时不可用，可以稍后人工重试；不会自动重试。',
    retryable: true,
  },
  invalid_response: {
    title: '后端返回格式与约定不符',
    detail: '响应没有通过条目、版本与结构校验，已拒绝显示。请确认管理端与后端版本匹配。',
    retryable: false,
  },
  failed: { title: '后端返回了错误', detail: '服务端未能完成这次知识读取，可以稍后重试。', retryable: true },
  network: {
    title: '无法连接后端',
    detail: '请求没有到达后端服务。请确认网络与网关可达后重试。',
    retryable: true,
  },
  timeout: { title: '后端响应超时', detail: '知识读取在限定时间内没有响应，可以稍后重试。', retryable: true },
  cancelled: {
    title: '读取已中断',
    detail: '这次读取被新的选择或页面切换取代，没有写入界面。',
    retryable: true,
  },
}

export function describeKnowledgeError(error: unknown): KnowledgeErrorCopy {
  if (!(error instanceof KnowledgeApiError)) {
    return { title: '知识读取失败', detail: '未能完成这次知识读取，请稍后重试。', retryable: true }
  }
  if (error.kind === 'unavailable' && error.code === 'knowledge_not_configured') {
    return {
      title: '知识服务尚未装配',
      detail: '服务组合根尚未显式装配知识服务，当前暂不可用；不会自动重试。',
      retryable: true,
    }
  }
  return COPY[error.kind]
}

export const LESSON_LABEL: Record<Lesson, string> = {
  TrialDoesNotProveProfit: '试测不证明盈利',
  CheckTraffic: '核对流量',
  ReconcileCost: '对账成本',
  ReviewQuality: '复核质量',
  Unknown: '未分类课题',
}

export const STATUS_LABEL: Record<RevisionStatus, string> = {
  Hypothesis: '假设',
  ObservedSupport: '观察到支持',
  Reviewed: '已复核',
  Invalidated: '已失效',
  NeedsCheck: '待核对',
}

export const STATUS_TONE: Record<RevisionStatus, Tone> = {
  Hypothesis: 'neutral',
  ObservedSupport: 'success',
  Reviewed: 'success',
  Invalidated: 'danger',
  NeedsCheck: 'warning',
}

export const REASON_LABEL: Record<RevisionReason, string> = {
  AgentSuggestion: 'Agent 建议',
  EvidenceUpdate: '证据更新',
  UserConfirmation: '人工确认',
  EvidenceExpired: '证据过期',
  Rollback: '回退形成',
}

/** details:null 时只说明详情不可查看，不猜原因、证据或状态。 */
export const NOT_VIEWABLE_COPY = '该版本详情不可查看。'
