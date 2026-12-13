import type { Component } from 'vue'
import {
  Ban,
  CheckCircle2,
  CircleHelp,
  CircleSlash,
  CircleX,
  Clock,
  Code,
  ClipboardCheck,
  Image,
  FlaskConical,
  Hourglass,
  LoaderCircle,
  RefreshCw,
  ShieldCheck,
  TestTube2,
  Wallet,
} from '@lucide/vue'
import type {
  ArtifactCategory,
  ArtifactServerState,
  Budget,
  CandidateStatus,
  CheckKind,
  JobStatus,
  Outcome,
  PlanSpec,
  Source,
} from '@/api/quality'
import { formatTimestamp, type StatusTone } from './catalog-format'

// 展示口径：
// - 只有 authorized_trial 能称为“正式实测”；夹具和模拟必须写明“非实测/非正式”。
// - 状态是服务端给的封闭码，这里只翻译，不推断通过、入库或同步。
// - 未收录的原因码原样显示，不猜含义。
// - 缺样本、缺字段留空（—），不补 0。

export interface CopyWithIcon {
  text: string
  tone: StatusTone
  icon: Component
}

export interface ReasonCopy {
  title: string
  detail: string
}

export function jobStatusCopy(status: JobStatus): CopyWithIcon {
  switch (status) {
    case 'queued':
      return { text: '排队中', tone: 'neutral', icon: Clock }
    case 'running':
      return { text: '执行中', tone: 'warning', icon: LoaderCircle }
    case 'completed':
      return { text: '已完成', tone: 'neutral', icon: CheckCircle2 }
    case 'blocked':
      return { text: '已阻止', tone: 'warning', icon: Ban }
    case 'cancelled':
      return { text: '已取消', tone: 'neutral', icon: CircleSlash }
    case 'unknown':
      return { text: '结果未知', tone: 'danger', icon: CircleHelp }
    case 'budget_exhausted':
      return { text: '预算耗尽', tone: 'warning', icon: Wallet }
    case 'superseded':
      return { text: '已被改版取代', tone: 'neutral', icon: RefreshCw }
    case 'expired':
      return { text: '已过期', tone: 'warning', icon: Hourglass }
  }
}

export function outcomeCopy(outcome: Outcome): CopyWithIcon {
  switch (outcome) {
    case 'passed':
      return { text: '通过', tone: 'success', icon: CheckCircle2 }
    case 'failed':
      return { text: '未通过', tone: 'danger', icon: CircleX }
    case 'insufficient_evidence':
      return { text: '证据不足', tone: 'warning', icon: CircleHelp }
    case 'not_configured':
      return { text: '未配置', tone: 'neutral', icon: CircleSlash }
    case 'not_applicable':
      return { text: '不适用', tone: 'neutral', icon: CircleSlash }
    case 'budget_exhausted':
      return { text: '预算耗尽', tone: 'warning', icon: Wallet }
  }
}

/** 来源标签：夹具与模拟永远带“非实测/非正式”，不与正式实测混称。 */
export function sourceCopy(source: Source): CopyWithIcon {
  switch (source) {
    case 'authorized_trial':
      return { text: '正式授权实测', tone: 'neutral', icon: ShieldCheck }
    case 'protocol_fixture':
      return { text: '协议夹具 · 非实测', tone: 'warning', icon: FlaskConical }
    case 'simulation':
      return { text: '模拟 · 非正式', tone: 'warning', icon: TestTube2 }
  }
}

interface CheckKindInfo {
  kind: CheckKind
  label: string
  /** 执行器当前是否已接线；未接线的必测项会得到 not_configured，不能算通过。 */
  configured: boolean
  note: string
}

export const CHECK_KINDS: readonly CheckKindInfo[] = [
  {
    kind: 'availability',
    label: '可用性',
    configured: true,
    note: '实际发送非流式请求，要求唯一完整答案；HTTP 成功才算通过。',
  },
  {
    kind: 'candy',
    label: '糖果算题',
    configured: true,
    note: '固定题库的整数算题；只有精确匹配规范整数才通过。',
  },
  {
    kind: 'cache_stability',
    label: '缓存稳定性',
    configured: true,
    note: '多次实发并采集缓存与延迟统计；缺少服务商字段按未知处理。',
  },
  {
    kind: 'model_authenticity',
    label: '模型验真',
    configured: false,
    note: '需要按绑定和方案版本登记本地样本库、摘要、预算与许可；未配置时不产生通过结论。',
  },
  {
    kind: 'veridrop',
    label: 'Veridrop 安全',
    configured: false,
    note: '正式安全接口尚未开通，选择必测只会得到未配置。',
  },
  {
    kind: 'html_drawing',
    label: 'HTML 绘画',
    configured: true,
    note: '已有执行分支；仍需目标的文本/HTML 能力、受信适配器与作品存储。只显示受限预览，不执行外来 HTML。',
  },
  {
    kind: 'image_generation',
    label: '生图',
    configured: true,
    note: '已有执行分支；仍需目标的图片能力、受信适配器与作品存储。缺能力标不适用，缺配置不算失败。',
  },
]

export function checkKindLabel(kind: CheckKind): string {
  return CHECK_KINDS.find((item) => item.kind === kind)?.label ?? kind
}

export function checkKindConfigured(kind: CheckKind): boolean {
  return CHECK_KINDS.find((item) => item.kind === kind)?.configured ?? false
}

const REASONS: Record<string, ReasonCopy> = {
  // 任务与执行
  scheduled: {
    title: '已登记，等待领取',
    detail: '执行已受理；202 只表示回执创建成功，逐线路结果要看任务状态与证据。',
  },
  claimed: {
    title: '已领取，正在执行',
    detail: '工作进程已领取这一轮；结果以逐轮证据为准。',
  },
  next_round: {
    title: '本轮已记录，等待下一轮',
    detail: '计划内还有轮次未执行，按配置的间隔继续。',
  },
  rounds_completed: {
    title: '全部轮次已通过',
    detail: '计划内所有轮次的必测项都通过；这只说明这条线路的结果，不等于已入库或已同步。',
  },
  checks_not_passed: {
    title: '有测项未通过',
    detail: '展开逐轮证据查看具体测项与样本原因；单测项通过不代表整体通过。',
  },
  plan_changed: {
    title: '方案已改版',
    detail: '旧领取立即失效；已经发出的请求仍按保守上界计费。',
  },
  lease_recovered: {
    title: '租约回收后重新排队',
    detail: '上一轮没有提交任何请求意图，重新领取不会重复计费。',
  },
  restart_unknown: {
    title: '重启时已有请求意图',
    detail: '为避免重复计费，不会自动重发；按未知结果处理。',
  },
  request_outcome_unknown: {
    title: '请求结果未知',
    detail: '同计划同线路的新操作会被拒绝，直到人工核对；本版本没有对账解除接口。',
  },
  not_configured: {
    title: '验证器或测项未配置',
    detail: '正式 Worker 默认未装配生产验证器；这不代表线路失败。',
  },
  authorization_denied: {
    title: '授权被拒绝或已撤回',
    detail: '需要服务端重新登记或恢复实例授权后才能执行。',
  },
  configure_forbidden: {
    title: '没有此目标的执行权限',
    detail: '当前账号缺少管理员身份或实例配置权限，读取目录不代表可以发起试测。',
  },
  administrator_cancelled: {
    title: '管理员已取消',
    detail: '已发出的请求不会自动退费；停止刷新只停止浏览器读取。',
  },
  prior_unknown: {
    title: '同线路存在未知结果',
    detail: '新的执行会被挡住，避免重复提交计费请求。',
  },
  target_busy: {
    title: '此线路仍有进行中的测试',
    detail: '请先查看已有任务回执，结束后再重测，避免不知情地重复计费。',
  },
  plan_disabled: {
    title: '方案已停用',
    detail: '停用后不会创建可执行任务；启用需要新的方案版本。',
  },
  target_not_registered: {
    title: '线路未登记为受信目标',
    detail: '需要服务端完成受信登记；界面不能代替登记，也不会用站点名称猜范围。',
  },
  scope_changed: {
    title: '登记范围已变化',
    detail: '实例或分组与冻结范围不一致；请显式改版，不要沿用旧版本再执行。',
  },
  registration_changed: {
    title: '登记版本已变化',
    detail: '登记内容已更新；重新执行前请核对线路范围。',
  },
  catalog_changed: {
    title: '目录版本已变化',
    detail: '站点、分组或线路的目录版本与快照不一致，需要在当前目录上重新确认。',
  },
  quote_unverified: {
    title: '报价未验证或已过期',
    detail: '当前报价不可比或已过期，不能作为执行依据。',
  },
  authorization_expired: {
    title: '授权已过期',
    detail: '快照里的授权时间已过；需要重新登记授权。',
  },
  periodic_forbidden: {
    title: '没有周期执行许可',
    detail: '计划字段不能自行授予周期权限；需要登记里的周期许可。',
  },
  simulation_not_formal: {
    title: '模拟来源不能正式执行',
    detail: '模拟或夹具来源不会进入正式质量链路。',
  },
  credential_unavailable: {
    title: '凭据不可用',
    detail: '目的限定凭据缺失、版本不匹配或尚未委托；不会把 Cookie 写进任务冒充委托。',
  },
  billing_not_configured: {
    title: '计费上界未配置',
    detail: '缺少受信口径的计费上界；正式 Worker 在验证前保持关闭。',
  },
  budget_limit: {
    title: '预算不足',
    detail: '已用保守预留达到计划或线路上限；不退款、不按不完整用量降额。',
  },
  simulated_evidence: {
    title: '只有模拟或夹具证据',
    detail: '不是正式授权实测，不能作为候选，也不能让同组其它模型晋级。',
  },

  // 样本与测项
  measured: { title: '已测量', detail: '该样本完成了计划内的测量。' },
  invalid_configuration: { title: '配置不合法', detail: '执行前的配置校验未通过。' },
  invalid_binding: { title: '模型映射不合法', detail: '请求模型与期望标准模型的映射不一致。' },
  token_rejected: { title: '令牌被拒绝', detail: '上游返回 401；凭据不可用或不匹配。' },
  forbidden: { title: '权限不足', detail: '上游返回 403。' },
  rate_limited: { title: '被限流', detail: '上游返回 429；不会自动重发。' },
  budget_after_rate_limit: {
    title: '限流后预算耗尽',
    detail: '限流重试上界已用尽，剩余样本不再发送。',
  },
  model_missing: { title: '上游缺少该模型', detail: '请求的模型名在上游不存在。' },
  timeout: { title: '请求超时', detail: '在单请求时限内没有完成；不会自动重发。' },
  request_error: { title: '请求失败', detail: '连接或传输失败，结果未知。' },
  upstream_error: { title: '上游错误', detail: '上游返回了错误状态或错误结构，正文不进入证据。' },
  unsupported_protocol: {
    title: '协议不支持',
    detail: '响应不符合非流式 OpenAI 兼容协议。',
  },
  incomplete_response: { title: '响应不完整', detail: '没有唯一完整答案；不会当作失败以外的通过。' },
  response_too_large: { title: '响应过大', detail: '超出 64 KiB 正文上限，已拒绝保存。' },
  candy_incorrect: {
    title: '糖果答案不正确',
    detail: '只有精确匹配规范整数才得分；解释句里碰巧出现数字不算通过。',
  },
  samples_insufficient: { title: '样本不足', detail: '成功样本少于计划要求的最小样本数。' },
  observation_too_short: { title: '观察窗口不足', detail: '整轮时长没有达到方案的最小观察窗。' },
  cache_fields_unknown: {
    title: '缺少缓存字段',
    detail: '服务商没有返回缓存统计，按未知处理，不能判定通过。',
  },
  cache_policy_failed: { title: '缓存策略未达标', detail: '缓存命中或延迟没有达到计划的缓存策略。' },
  check_not_configured: { title: '测项未配置', detail: '该测项的正式接口尚未接线。' },
  capability_absent: { title: '上游能力缺失', detail: '上游没有声明这项能力，可以标记不适用。' },
  adapter_pending: { title: '适配器待接线', detail: '后端适配器仍未接入，不能产生证据。' },
  reference_missing: { title: '缺少受限引用', detail: '作品证据缺少受限存储引用。' },
  reference_invalid: { title: '受限引用无效', detail: '引用的摘要或媒体类型校验失败。' },
  reference_unlicensed: { title: '引用许可未批准', detail: '样本或作品许可尚未批准。' },
  expected_model_uncovered: {
    title: '预期模型不在检测覆盖范围',
    detail: '检测库没有覆盖期望的标准模型，不能给出身份结论。',
  },
  sample_binding_mismatch: {
    title: '样本不属于同一绑定',
    detail: '样本的线路、分组或映射与当前测项不一致，已排除。',
  },
  detector_unknown: { title: '检测结论未知', detail: '检测器没有给出可用的身份结论。' },
  detector_not_model: { title: '判定不是该模型', detail: '检测器认为样本不是期望的标准模型。' },
  ranked_candidates_only: {
    title: '只有排名候选',
    detail: '排名和分数不是身份保证，需要人工多轮复核。',
  },
  synthetic_evidence: { title: '合成证据', detail: '合成来源不能代表授权实测。' },
}

/** 未收录的原因码原样返回，界面不猜含义。 */
export function describeReason(code: string): ReasonCopy {
  const known = REASONS[code]
  if (known) return known
  return {
    title: code,
    detail: '服务端返回了当前界面未收录的原因码；请按该码核对后端版本，不要据此推断通过。',
  }
}

export function hasReasonCopy(code: string): boolean {
  return code in REASONS
}

export function candidateCopy(status: CandidateStatus | string): CopyWithIcon {
  switch (status) {
    case 'pending_confirmation':
      return { text: '待管理员确认', tone: 'warning', icon: Hourglass }
    case 'insufficient_evidence':
      return { text: '证据不足', tone: 'warning', icon: CircleHelp }
    case 'simulated_evidence':
      return { text: '只有模拟或夹具证据', tone: 'warning', icon: FlaskConical }
    case 'scope_revoked':
      return { text: '范围或授权已撤回', tone: 'danger', icon: Ban }
    case 'scope_changed':
      return { text: '登记范围已变化', tone: 'warning', icon: Ban }
    default:
      // 其余状态复用任务原因码的说明；未收录的码原样显示。
      return { text: describeReason(status).title, tone: 'warning', icon: CircleHelp }
  }
}

/** 候选状态的具体说明；候选相关状态单独写，其余复用原因码文案。 */
export function candidateDetail(status: CandidateStatus | string): string {
  switch (status) {
    case 'pending_confirmation':
      return '服务端刚刚重新核对过授权、版本与证据。这只是一条线路的待确认候选，不会自动同步，也不会让同组其它模型晋级。'
    case 'insufficient_evidence':
      return '同一线路同一冻结快照至少需要两轮连续通过、适用必要项全部通过，并达到方案观察窗，才会出现候选。'
    case 'scope_revoked':
      return '执行后实例授权或目的限定凭据已变化；需要重新登记授权后再执行。'
    case 'scope_changed':
      return '这个任务冻结的登记范围与方案当前范围不一致，服务端不给出候选。请重新核对线路、分组与实例范围，并显式改版后再执行；这里没有自动同步，也不会沿用旧结果。'
    case 'plan_changed':
      return '方案已改版或停用；旧版本证据不能作为候选。'
    case 'simulated_evidence':
      return '夹具或模拟证据不能代表正式授权实测，服务端不会为它生成候选。'
    default:
      return describeReason(status).detail
  }
}

export function planEnabledCopy(spec: Pick<PlanSpec, 'enabled'>): CopyWithIcon {
  return spec.enabled
    ? { text: '已启用', tone: 'success', icon: CheckCircle2 }
    : { text: '已停用', tone: 'neutral', icon: CircleSlash }
}

/** 稳定键规则与迁移里的约束一致：小写字母开头，后面只允许小写字母、数字、下划线。 */
export function planKeyError(key: string): string | null {
  if (!key) return '请填写稳定键'
  if (key.length > 64) return '稳定键最多 64 个字符'
  if (!/^[a-z]/.test(key)) return '稳定键必须以小写字母开头'
  if (!/^[a-z0-9_]+$/.test(key)) return '稳定键只能包含小写字母、数字和下划线'
  return null
}

/** 稳定键一旦保存就不能改，用于编辑态只读显示。 */
export function planKeyHint(key: string): string {
  return planKeyError(key) ? '稳定键不符合服务端约束' : '稳定键用于累计预算，改版不会清零'
}

export function formatInt(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return '未记录'
  const text = Math.trunc(value).toString()
  return text.replace(/\B(?=(\d{3})+(?!\d))/g, ',')
}

/** 人民币微元 → ¥ 元。整数运算，避免把浮点误差显示成金额。 */
export function formatCnyFromMicros(micros: number | null | undefined): string {
  if (micros === null || micros === undefined || !Number.isSafeInteger(micros)) return '未记录'
  const sign = micros < 0 ? '-' : ''
  const abs = Math.abs(micros)
  const yuan = Math.floor(abs / 1_000_000)
  const cents = Math.floor((abs % 1_000_000) / 10_000)
  return `${sign}¥${formatInt(yuan)}.${String(cents).padStart(2, '0')}`
}

export function formatBudget(budget: Budget | null | undefined): string {
  if (!budget) return '未记录'
  return `${formatInt(budget.requests)} 次 · ${formatInt(budget.tokens)} tokens · ${formatCnyFromMicros(
    budget.cost_micros_cny,
  )}`
}

export function formatSeconds(seconds: number | null | undefined): string {
  if (seconds === null || seconds === undefined || !Number.isInteger(seconds)) return '未记录'
  if (seconds < 60) return `${seconds} 秒`
  if (seconds % 86_400 === 0) return `${seconds / 86_400} 天`
  if (seconds % 3_600 === 0) return `${seconds / 3_600} 小时`
  if (seconds % 60 === 0) return `${seconds / 60} 分钟`
  return `${seconds} 秒`
}

export function formatMs(milliseconds: number | null | undefined): string {
  if (milliseconds === null || milliseconds === undefined || !Number.isFinite(milliseconds)) {
    return '未记录'
  }
  if (milliseconds < 1_000) return `${Math.trunc(milliseconds)} 毫秒`
  if (milliseconds % 1_000 === 0) return `${formatInt(milliseconds / 1_000)} 秒`
  return `${Math.round(milliseconds / 100) / 10} 秒`
}

/** 证据里的时间戳是 epoch 毫秒；非法或缺失不补成 1970。 */
export function formatEpochMs(milliseconds: number | null | undefined): string {
  if (
    milliseconds === null ||
    milliseconds === undefined ||
    !Number.isFinite(milliseconds) ||
    milliseconds <= 0
  ) {
    return '未记录'
  }
  return formatTimestamp(new Date(milliseconds).toISOString())
}

export function formatPeriodic(spec: Pick<PlanSpec, 'periodic_seconds'>): string {
  return spec.periodic_seconds === null
    ? '仅手动执行'
    : `每 ${formatSeconds(spec.periodic_seconds)}`
}

/** 百分比：分母为 0 时返回 null，界面显示“—”，不补 0。 */
export function formatPercent(part: number, whole: number): string | null {
  if (!Number.isFinite(part) || !Number.isFinite(whole) || whole <= 0) return null
  return `${Math.round((part / whole) * 100)}%`
}

export function formatCoverage(successful: number, attempted: number): string {
  const percent = formatPercent(successful, attempted)
  return percent === null ? '无样本' : `${successful} / ${attempted}（${percent}）`
}

export type { StatusTone }

// ---- 受限作品展示 ----
// 状态只翻译服务端的三个封闭码；没有任何“已通过/可入库”的说法。

export function artifactStateCopy(state: ArtifactServerState): CopyWithIcon {
  switch (state) {
    case 'manual_review_required':
      return { text: '待人工复核', tone: 'warning', icon: ClipboardCheck }
    case 'unavailable':
      return { text: '暂不可用（尚未存储）', tone: 'neutral', icon: CircleSlash }
    case 'expired':
      return { text: '已过期（正文已清除）', tone: 'neutral', icon: Hourglass }
  }
}

export function artifactCategoryCopy(category: ArtifactCategory): {
  text: string
  icon: Component
  fileHint: string
} {
  return category === 'html_drawing'
    ? { text: 'HTML 绘画', icon: Code, fileHint: 'HTML 附件' }
    : { text: '生图', icon: Image, fileHint: 'PNG 图片附件' }
}

/** 尺寸缺失就显示“—”，不补 0×0。 */
export function formatDimensions(width: number | null, height: number | null): string {
  return width !== null && height !== null ? `${width} × ${height} px` : '—'
}

/** 后端复核判据（scene-review-v1）：四项都需要人工逐项给出，当前没有受信提交接口。 */
export const ARTIFACT_REVIEW_CRITERIA: readonly string[] = [
  '物体与颜色',
  '空间关系',
  '视觉清晰度',
  '静态安全呈现',
]

export function describeRejectedArtifact(reason: string): string {
  switch (reason) {
    case 'bad_reference':
      return '作品引用格式异常，已拒绝并禁用下载'
    case 'bad_digest':
      return '作品摘要格式异常，已拒绝并禁用下载'
    case 'bad_media':
      return '作品媒体类型与样本类别不一致，已拒绝并禁用下载'
    case 'bad_sample':
      return '样本标识异常，已拒绝'
    case 'bad_state':
      return '作品状态不是已知值，已拒绝'
    default:
      return '作品条目结构异常，已拒绝'
  }
}
