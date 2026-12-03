import type {
  ApprovalAuditDetails,
  ApprovalAuditEntry,
  ApprovalBindingAuditEntry,
  ApprovalDecision,
  ApprovalTask,
  IntakeJob,
} from '@/api/intake'
import type { StatusCopy, StatusTone } from './catalog-format'

// 审批展示规则：
// - 审批只写入本地模拟绑定任务；不得写成已绑定、已同步或已向真实下游提交。
// - 当前决定/版本与历史任务、历史审计分区展示；历史回读不证明本次提交成功。
// - 只显示 DTO 白名单字段；界面不接收、不拼接、不回显原始 JSON 或凭据。

export const APPROVAL_MAX_LIST = 100
export const APPROVAL_MAX_TEXT = 256

/** 只有规则来源、模拟执行且已达标待确认的任务才可能被决定。 */
export function isApprovableJob(job: Pick<IntakeJob, 'source' | 'simulated' | 'status'>): boolean {
  return (
    job.source === 'rule' &&
    job.simulated === true &&
    job.status === 'passed_pending_confirmation'
  )
}

/**
 * 从服务端规则快照读取精确目标。Rule 在 Rust 侧把 RuleSpec 展平，
 * 因此 target 直接在 rule_snapshot.target，而不是 spec.target。
 * 缺失或形状不符时返回 null：界面据此不提供决定入口，避免用猜测目标提交写请求。
 */
export function ruleTargetFromSnapshot(
  snapshot: Record<string, unknown> | null | undefined,
): { instance_id: string; group_id: string } | null {
  if (!snapshot) return null
  const target = snapshot.target
  if (typeof target !== 'object' || target === null || Array.isArray(target)) return null
  const record = target as Record<string, unknown>
  const instanceId = record.instance_id
  const groupId = record.group_id
  if (typeof instanceId !== 'string' || !instanceId.trim() || instanceId.length > 128) return null
  if (typeof groupId !== 'string' || !groupId.trim() || groupId.length > 128) return null
  return { instance_id: instanceId, group_id: groupId }
}

export function approvalDecisionCopy(decision: ApprovalDecision | null): string {
  if (decision === 'approve') return '批准'
  if (decision === 'reject') return '拒绝'
  return '未决定'
}

export function approvalDecisionTone(decision: ApprovalDecision | null): StatusTone {
  if (decision === 'approve') return 'success'
  if (decision === 'reject') return 'danger'
  return 'neutral'
}

/** 当前审批决定与版本；与历史任务、回读审计分开呈现。 */
export function approvalCurrentCopy(
  version: number,
  decision: ApprovalDecision | null,
): StatusCopy {
  return { text: `${approvalDecisionCopy(decision)} · v${version}`, tone: approvalDecisionTone(decision) }
}

/** 任务状态是服务端稳定码；未知码仍按已校验的限长码展示，不猜语义。 */
export function approvalTaskStatusCopy(status: string): string {
  switch (status) {
    case 'queued':
      return '排队中'
    case 'submitted':
      return '已提交模拟写入'
    case 'retryable_not_submitted':
      return '可重试（未提交）'
    case 'succeeded':
      return '模拟写入完成'
    case 'failed':
      return '模拟写入失败'
    case 'blocked':
      return '已阻止'
    case 'unknown':
      return '结果未知'
    default:
      return status
  }
}

export function approvalEventCopy(event: string): string {
  switch (event) {
    case 'approve':
      return '批准'
    case 'reject':
      return '拒绝'
    default:
      return event
  }
}

export function approvalBindingStateCopy(state: string): string {
  switch (state) {
    case 'queued':
      return '排队中'
    case 'submitted':
      return '已提交模拟写入'
    case 'retryable_not_submitted':
      return '可重试（未提交）'
    case 'succeeded':
      return '模拟写入完成'
    case 'failed':
      return '模拟写入失败'
    case 'blocked':
      return '已阻止'
    case 'unknown':
      return '结果未知'
    default:
      return state
  }
}

export interface ApprovalDetailLine {
  label: string
  value: string
}

/** 审批审计 details 的显示白名单：只列出已解析的安全字段。 */
export function approvalAuditDetailLines(details: ApprovalAuditDetails): ApprovalDetailLine[] {
  const lines: ApprovalDetailLine[] = []
  if (details.actor_id !== null) lines.push({ label: '操作者', value: `#${details.actor_id}` })
  if (details.rule_version !== null) lines.push({ label: '规则版本', value: `v${details.rule_version}` })
  if (details.plan_version !== null) lines.push({ label: '方案版本', value: `v${details.plan_version}` })
  if (details.model !== null) lines.push({ label: '模型', value: details.model })
  lines.push({ label: '模拟', value: details.simulated ? '是' : '否' })
  return lines
}

/** 历史审计条目的稳定引用白名单。 */
export function approvalAuditReferenceLines(entry: ApprovalAuditEntry): ApprovalDetailLine[] {
  return [
    { label: '审批版本', value: `v${entry.approval_version}` },
    { label: '实例', value: `#${entry.instance_id}` },
  ]
}

export function approvalBindingReferenceLines(
  entry: ApprovalBindingAuditEntry,
): ApprovalDetailLine[] {
  const lines: ApprovalDetailLine[] = [
    { label: '模拟绑定', value: entry.binding_id },
    { label: '状态', value: approvalBindingStateCopy(entry.state) },
    { label: '审批版本', value: `v${entry.approval_version}` },
    { label: '规则版本', value: `v${entry.rule_version}` },
    { label: '方案版本', value: `v${entry.plan_version}` },
  ]
  if (entry.operation_id !== null) lines.push({ label: '操作', value: entry.operation_id })
  if (entry.instance !== null) lines.push({ label: '实例', value: entry.instance })
  if (entry.group !== null) lines.push({ label: '分组', value: entry.group })
  if (entry.model !== null) lines.push({ label: '模型', value: entry.model })
  lines.push({ label: '模拟', value: entry.simulated ? '是' : '否' })
  return lines
}

export interface ApprovalTaskView {
  approval_version: number
  status: string
  statusText: string
  attempts: number
  reason: string | null
}

/** 任务可能是更早审批版本的历史回读；界面必须与当前决定分开。 */
export function approvalTaskView(task: ApprovalTask): ApprovalTaskView {
  return {
    approval_version: task.approval_version,
    status: task.status,
    statusText: approvalTaskStatusCopy(task.status),
    attempts: task.attempts,
    reason: task.reason,
  }
}
