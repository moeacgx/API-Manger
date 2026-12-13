import type { Component } from 'vue'
import { Ban, Check, CircleSlash, CircleX, Clock, LoaderCircle } from '@lucide/vue'
import type {
  ExecutionOutcome,
  ExecutionStatus,
  IntakeJob,
  IntakeRule,
  JobStatus,
  MatchMode,
  TestCheck,
} from '@/api/intake'
import { formatMultiplier, formatTimestamp, type StatusCopy } from './catalog-format'

export { formatTimestamp }

// 入库展示规则：
// - 达标只能说“模拟测试达标 · 待管理员确认”，不能写成已入库或已同步。
// - 倍率缺项显示原因，不补 0。
// - 筛选、折叠只改变显示范围，不改变规则的匹配和执行范围。

export const PASS_PENDING_TEXT = '模拟测试达标 · 待管理员确认'

export function jobStatusCopy(status: JobStatus): StatusCopy {
  switch (status) {
    case 'queued':
      return { text: '排队中', tone: 'neutral' }
    case 'running':
      return { text: '测试中', tone: 'warning' }
    case 'passed_pending_confirmation':
      return { text: PASS_PENDING_TEXT, tone: 'success' }
    case 'failed':
      return { text: '未通过', tone: 'danger' }
    case 'blocked':
      return { text: '已阻止', tone: 'warning' }
    case 'not_applicable':
      return { text: '不适用', tone: 'neutral' }
  }
}

/**
 * 结果符号：先靠形状区分状态，颜色只作辅助，文字仍是最完整的口径。
 * - 模拟达标只写「通过」，不把「待管理员确认」重复到每个测项；
 *   任务级的「待确认」只在队列行出现一次。
 * - 失败、阻止、不适用、排队、运行各有不同图形，同名形状不复用。
 */
export interface JobStatusGlyph {
  icon: Component
  /** 单条证据的简短结果；通过只说「通过」。 */
  result: string
  /** 队列任务行的简短状态；达标尚未确认时写「待确认」。 */
  queue: string
}

export function jobStatusGlyph(status: JobStatus): JobStatusGlyph {
  switch (status) {
    case 'queued':
      return { icon: Clock, result: '排队中', queue: '排队中' }
    case 'running':
      return { icon: LoaderCircle, result: '测试中', queue: '测试中' }
    case 'passed_pending_confirmation':
      return { icon: Check, result: '通过', queue: '待确认' }
    case 'failed':
      return { icon: CircleX, result: '未通过', queue: '未通过' }
    case 'blocked':
      return { icon: Ban, result: '已阻止', queue: '已阻止' }
    case 'not_applicable':
      return { icon: CircleSlash, result: '不适用', queue: '不适用' }
  }
}

/**
 * 执行状态：completed 只表示已遍历创建时的范围，不代表模型通过，
 * 因此这里刻意不用绿色成功语义。
 */
export function executionStatusCopy(status: ExecutionStatus): StatusCopy {
  switch (status) {
    case 'queued':
      return { text: '执行排队中', tone: 'neutral' }
    case 'running':
      return { text: '执行处理中', tone: 'warning' }
    case 'completed':
      return { text: '范围已遍历', tone: 'neutral' }
    case 'blocked':
      return { text: '执行已阻止', tone: 'danger' }
  }
}

export function executionOutcomeCopy(outcome: ExecutionOutcome): StatusCopy {
  switch (outcome) {
    case 'created':
      return { text: '新建任务', tone: 'success' }
    case 'reused':
      return { text: '沿用任务', tone: 'neutral' }
    case 'excluded':
      return { text: '排除', tone: 'warning' }
  }
}

export const JOB_STATUS_FILTERS: { value: JobStatus | 'all'; label: string }[] = [
  { value: 'all', label: '全部状态' },
  { value: 'queued', label: '排队中' },
  { value: 'running', label: '测试中' },
  { value: 'passed_pending_confirmation', label: '待管理员确认' },
  { value: 'failed', label: '未通过' },
  { value: 'blocked', label: '已阻止' },
  { value: 'not_applicable', label: '不适用' },
]

export function ruleStatusCopy(rule: Pick<IntakeRule, 'enabled'>): StatusCopy {
  return rule.enabled
    ? { text: '已启用', tone: 'success' }
    : { text: '已停用', tone: 'neutral' }
}

export function matchModeCopy(mode: MatchMode): string {
  return mode === 'all' ? '全部标签' : '任一标签'
}

export function checkCopy(check: TestCheck): string {
  switch (check) {
    case 'availability':
      return '可用性'
    case 'text_authenticity':
      return '文本真实性'
    case 'image':
      return '绘画（本期不适用）'
  }
}

/** 倍率：只接受十进制字符串；空值说明为未记录，不写 0。 */
export function formatSnapshot(value: string | null | undefined): string {
  if (value === null || value === undefined || value.trim() === '') return '未记录'
  return formatMultiplier(value) ?? '未记录'
}

export function formatMaxMultiplier(value: string | null | undefined): string {
  if (!value || value.trim() === '') return '未设置'
  return formatMultiplier(value) ?? '上限无法识别'
}

export function formatPlan(plan: { key: string; version: number; rounds: number }): string {
  return `${plan.key} · v${plan.version} · ${plan.rounds} 轮`
}

export const UNSPECIFIED_GROUP_NAME = '未指定分组'

export interface RulePurposeGroup {
  purposeKey: string
  purposeName: string
  instances: RuleInstanceGroup[]
}

export interface RuleInstanceGroup {
  instanceId: string
  instanceName: string
  groups: RuleTargetGroup[]
}

export interface RuleTargetGroup {
  /** null 表示规则没有指定目标分组，单独成组。 */
  groupId: string | null
  groupName: string
  rules: IntakeRule[]
}

/**
 * 目标上可能由服务端附带可读名称；没有名称时保留稳定标识。
 * 这里只读不写，名称缺失不影响分组与匹配。
 */
type NamedTarget = IntakeRule['target'] & {
  instance_name?: unknown
  instanceName?: unknown
  group_name?: unknown
  groupName?: unknown
}

function firstText(...values: unknown[]): string | null {
  for (const value of values) {
    if (typeof value === 'string' && value.trim() !== '') return value.trim()
  }
  return null
}

export function targetInstanceName(target: IntakeRule['target']): string {
  const named = target as NamedTarget
  return firstText(named.instance_name, named.instanceName) ?? target.instance_id
}

export function targetGroupName(target: IntakeRule['target']): string {
  if (target.group_id === null || target.group_id === undefined) return UNSPECIFIED_GROUP_NAME
  const named = target as NamedTarget
  return firstText(named.group_name, named.groupName) ?? target.group_id
}

/**
 * 规则按「用途 → 下游实例 → 目标分组」聚合。
 * 后端规则没有用途字段：用途取自规则标签在目录中的分类，取第一个可解析的类别，
 * 解析不到时归入“未分类”。同一实例下的不同目标分组各自成组，
 * 未指定分组（group_id 为空）单独成组，不与其他分组混在一起。
 * 这里只决定展示结构，成员与匹配范围完全来自服务端。
 */
export function groupRules(
  rules: readonly IntakeRule[],
  categoryOf: (tagKey: string) => string | null,
): RulePurposeGroup[] {
  const purposes = new Map<string, RulePurposeGroup>()
  for (const rule of rules) {
    if (rule.deleted) continue
    let categoryKey: string | null = null
    for (const tagKey of rule.tag_keys) {
      const value = categoryOf(tagKey)
      if (value) {
        categoryKey = value
        break
      }
    }
    const purposeKey = categoryKey ?? 'uncategorized'
    const purposeName = categoryKey ?? '未分类'

    let purpose = purposes.get(purposeKey)
    if (!purpose) {
      purpose = { purposeKey, purposeName, instances: [] }
      purposes.set(purposeKey, purpose)
    }

    const instanceId = rule.target.instance_id
    let instance = purpose.instances.find((item) => item.instanceId === instanceId)
    if (!instance) {
      instance = { instanceId, instanceName: targetInstanceName(rule.target), groups: [] }
      purpose.instances.push(instance)
    }

    const groupId = rule.target.group_id ?? null
    let target = instance.groups.find((item) => item.groupId === groupId)
    if (!target) {
      target = { groupId, groupName: targetGroupName(rule.target), rules: [] }
      instance.groups.push(target)
    }
    target.rules.push(rule)
  }
  return [...purposes.values()]
}

export function purposeOptions(groups: readonly RulePurposeGroup[]): { key: string; name: string }[] {
  return groups.map((group) => ({ key: group.purposeKey, name: group.purposeName }))
}

export function jobSiteOptions(jobs: readonly IntakeJob[]): { id: string; name: string }[] {
  const seen = new Map<string, string>()
  for (const job of jobs) {
    const id = job.candidate.site_id
    if (!seen.has(id)) seen.set(id, job.candidate.site_name?.trim() || id)
  }
  return [...seen.entries()].map(([id, name]) => ({ id, name }))
}

export function jobModelName(job: IntakeJob): string {
  return job.candidate.model_name?.trim() || job.candidate.model_key
}

export function jobSiteName(job: IntakeJob): string {
  return job.candidate.site_name?.trim() || job.candidate.site_id
}

export function jobGroupName(job: IntakeJob): string {
  return job.candidate.group_name?.trim() || job.candidate.group_id
}

export function jobRuleLabel(job: IntakeJob): string {
  if (job.source === 'manual') return '目录手动选模'
  if (job.rule_id === null) return '规则'
  const version = job.rule_version === null ? '' : ` · v${job.rule_version}`
  return `规则${version}`
}

export function formatRounds(job: Pick<IntakeJob, 'completed_rounds' | 'plan'>): string {
  return `${job.completed_rounds}/${job.plan.rounds} 轮`
}

/** 模拟执行器口径：结果不得被读成真实模型请求。 */
export function executorLabel(job: Pick<IntakeJob, 'simulated' | 'plan'>): string {
  return job.simulated ? '模拟执行器' : job.plan.executor
}

export function formatJobTimestamp(job: Pick<IntakeJob, 'created_at'>): string {
  return formatTimestamp(job.created_at)
}

/**
 * 后端原因码 → 管理员可读说明。未知原因码原样显示，不猜语义。
 * 依据 docs/intake-api.md 的稳定原因码清单。
 */
export function reasonLabel(code: string): string {
  switch (code) {
    case 'site_uncollected':
      return '站点未收录'
    case 'site_unauthorized':
      return '站点未授权'
    case 'group_unlisted':
      return '分组未上架'
    case 'line_unlisted':
      return '模型线路未上架'
    case 'quote_unverified':
      return '报价待核对'
    case 'quote_stale':
      return '报价已过期'
    case 'quote_incomparable':
      return '无可比报价口径'
    case 'multiplier_exceeded':
      return '超出倍率上限'
    case 'tags_not_matched':
      return '标签未命中'
    case 'rule_disabled':
      return '规则已停用'
    case 'suggestion_unconfirmed':
      return '仅建议命中，需人工确认标签'
    case 'multiplier_below_min':
      return '折算倍率低于下限'
    case 'account_unauthorized':
      return '本账号缺少有效连接或许可'
    case 'target_conflict':
      return '目标冲突'
    case 'rule_version_changed':
      return '规则版本已变化'
    case 'plan_changed':
      return '测试方案已变化'
    case 'quote_changed':
      return '报价已变化'
    case 'site_or_authorization_changed':
      return '收录或授权已变化'
    case 'line_changed':
      return '线路已变化'
    case 'tags_or_group_changed':
      return '标签或分组已变化'
    case 'rule_deleted':
      return '规则已删除'
    case 'simulation_fixture_unmapped':
      return '模拟夹具未覆盖该模型'
    case 'simulation_image_not_supported':
      return '绘画测项本期不适用'
    default:
      return code
  }
}

export function reasonList(codes: readonly string[]): string {
  return codes.map(reasonLabel).join('、')
}
