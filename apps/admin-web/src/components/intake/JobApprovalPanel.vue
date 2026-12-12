<script setup lang="ts">
import { computed, ref } from 'vue'
import { ClipboardList, LoaderCircle, ShieldCheck, TriangleAlert } from '@lucide/vue'
import type { ApprovalDecision, IntakeJob } from '@/api/intake'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import type { ApprovalState } from '@/composables/useIntake'
import { describeIntakeError, isIntakeRetryable } from '@/lib/intake-error'
import {
  approvalAuditDetailLines,
  approvalAuditReferenceLines,
  approvalBindingReferenceLines,
  approvalDecisionCopy,
  approvalDecisionTone,
  approvalEventCopy,
  approvalTaskView,
  isApprovableJob,
  ruleTargetFromSnapshot,
} from '@/lib/intake-approval'

// 单模型任务详情里的审批入口：
// - 只对规则任务渲染；手动任务没有审批路由。
// - 读取必须由管理员显式点击，展开任务不会预取。
// - 决定只写入本地模拟绑定任务，绝不向真实下游发起请求。
const props = defineProps<{
  job: IntakeJob
  state?: ApprovalState | null
  /** 是否为队列中第一条未决定的已载入合格任务。 */
  canDecide?: boolean
  /** 角色只是界面提示；实际授权与资格由服务端校验。 */
  roleHint?: string | null
}>()

const emit = defineEmits<{
  load: []
  decide: [decision: ApprovalDecision, expectedVersion: number]
}>()

const target = computed(() => ruleTargetFromSnapshot(props.job.rule_snapshot))
const view = computed(() => props.state?.view ?? null)
const phase = computed(() => props.state?.phase ?? 'idle')
const submission = computed(() => props.state?.submission ?? null)
const task = computed(() => (view.value?.task ? approvalTaskView(view.value.task) : null))
const isReader = computed(() => props.roleHint === 'reader')
const busy = computed(() => submission.value?.phase === 'sending')
const errorCopy = computed(() =>
  phase.value === 'error' && props.state?.error
    ? describeIntakeError(props.state.error)
    : null,
)
const submissionCopy = computed(() =>
  submission.value?.error ? describeIntakeError(submission.value.error) : null,
)
const acceptedVersion = computed(() =>
  submission.value?.phase === 'accepted' ? submission.value.acceptedVersion : null,
)
/** 已接受的确定结果与之后读取的当前视图是否不同。 */
const currentDiffersFromAccepted = computed(() => {
  const accepted = submission.value
  if (!accepted || accepted.phase !== 'accepted' || accepted.acceptedVersion === null) return false
  if (!view.value) return false
  return (
    view.value.version !== accepted.acceptedVersion || view.value.decision !== accepted.decision
  )
})

const canSubmit = computed(
  () =>
    props.job.source === 'rule' &&
    isApprovableJob(props.job) &&
    props.canDecide === true &&
    !isReader.value &&
    !busy.value &&
    submission.value?.phase !== 'accepted' &&
    submission.value?.phase !== 'sending' &&
    (submission.value === null || submission.value.reverified) &&
    target.value !== null &&
    view.value !== null &&
    view.value.job_id === props.job.id &&
    view.value.decision === null &&
    view.value.simulated === true &&
    Number.isSafeInteger(view.value.version) &&
    view.value.version >= 0,
)

const blockedReason = computed(() => {
  if (props.job.source !== 'rule' || !isApprovableJob(props.job)) {
    return '只有规则来源、模拟执行且已达标待确认的任务可以提交决定。'
  }
  if (isReader.value) {
    return '当前角色仅可查看审批记录；提交决定需要服务端授予 approve_bind 权限。'
  }
  if (!target.value) {
    return '服务端规则快照没有可核对的目标实例与分组，暂不能提交审批。'
  }
  if (!view.value) return null
  if (!view.value.simulated) {
    return '服务端未把该审批标记为模拟，本界面不提供决定。'
  }
  if (submission.value?.phase === 'accepted') {
    return '本次提交已确认；如需再次变更，请由有权限的审批人重新处理。'
  }
  if (view.value.decision !== null) {
    return '该任务已有审批决定；如需变更，请由有权限的审批人处理。'
  }
  if (submission.value?.phase === 'sending') return null
  if (submission.value && !submission.value.reverified) {
    return '上一次提交的结果尚未通过重新读取确认；请先重新读取审批状态，再决定是否再次提交。'
  }
  if (props.canDecide !== true) {
    return '只有队列中第一条未决定的待确认任务可以提交；请先处理更早的任务。'
  }
  return null
})

const confirmOpen = ref(false)
const pendingDecision = ref<ApprovalDecision | null>(null)
const capturedVersion = ref<number | null>(null)
const raceMessage = ref<string | null>(null)

function requestLoad() {
  emit('load')
}

function openConfirm(decision: ApprovalDecision) {
  if (!canSubmit.value || !view.value) return
  pendingDecision.value = decision
  capturedVersion.value = view.value.version
  raceMessage.value = null
  confirmOpen.value = true
}

function closeConfirm() {
  confirmOpen.value = false
  pendingDecision.value = null
  capturedVersion.value = null
}

/**
 * 只提交一次。确认前再次核对任务、模型、目标与捕获的审批版本；
 * 任一不一致就关闭并提示重新读取，绝不发第二个写请求。
 */
function confirmDecision() {
  const current = view.value
  const chosen = pendingDecision.value
  const version = capturedVersion.value
  if (
    !current ||
    chosen === null ||
    version === null ||
    current.job_id !== props.job.id ||
    current.version !== version ||
    current.decision !== null ||
    !canSubmit.value
  ) {
    closeConfirm()
    raceMessage.value = '审批状态已变化或不再可提交；已取消本次提交，请重新读取审批记录。'
    return
  }
  emit('decide', chosen, version)
  closeConfirm()
}
</script>

<template>
  <section
    v-if="job.source === 'rule'"
    data-testid="job-approval"
    class="mt-3 rounded-md border bg-card p-4"
    aria-labelledby="approval-panel-title"
  >
    <div class="flex flex-wrap items-start justify-between gap-2">
      <div class="min-w-0">
        <h4 id="approval-panel-title" class="flex items-center gap-1.5 text-sm font-semibold">
          <ShieldCheck class="size-4 text-success" aria-hidden="true" />
          审批记录（模拟）
        </h4>
        <p class="mt-1 text-xs leading-relaxed text-muted-foreground">
          审批只写入本地模拟绑定任务，不会向任何下游实例发起真实请求。记录需显式读取，展开任务不会自动请求。
        </p>
      </div>
      <Button
        v-if="phase === 'idle'"
        variant="outline"
        size="sm"
        type="button"
        @click="requestLoad"
      >
        查看审批记录
      </Button>
      <Button
        v-else-if="phase === 'ready'"
        variant="outline"
        size="sm"
        type="button"
        :disabled="busy"
        @click="requestLoad"
      >
        刷新审批记录
      </Button>
    </div>

    <div
      v-if="phase === 'idle'"
      class="mt-3 rounded-md border border-dashed p-3 text-xs text-muted-foreground"
    >
      尚未读取审批记录。点击「查看审批记录」后才会请求服务端。
    </div>

    <p
      v-else-if="phase === 'loading'"
      role="status"
      class="mt-3 flex items-center gap-2 text-sm text-muted-foreground"
    >
      <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
      正在读取审批记录…
    </p>

    <Alert v-else-if="phase === 'error'" variant="destructive" class="mt-3">
      <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
      <div class="grid gap-1">
        <AlertTitle>{{ errorCopy?.title }}</AlertTitle>
        <AlertDescription>{{ errorCopy?.detail }}</AlertDescription>
        <div v-if="state?.error && isIntakeRetryable(state.error)" class="mt-2">
          <Button variant="outline" size="sm" type="button" @click="requestLoad">重新读取</Button>
        </div>
      </div>
    </Alert>

    <template v-else-if="phase === 'ready' && view">
      <div class="mt-3 grid gap-2 rounded-md border bg-muted/30 p-3 sm:grid-cols-[minmax(0,1fr)_auto] sm:items-center">
        <div>
          <p class="text-xs text-muted-foreground">当前审批状态（最近读取）</p>
          <p class="text-sm font-medium">v{{ view.version }}</p>
        </div>
        <div class="flex flex-wrap items-center gap-2">
          <Badge :variant="approvalDecisionTone(view.decision)">
            {{ approvalDecisionCopy(view.decision) }}
          </Badge>
          <Badge variant="neutral">{{ view.simulated ? '模拟' : '非模拟' }}</Badge>
        </div>
      </div>
      <p v-if="!view.simulated" class="mt-2 text-xs text-danger">
        服务端未把该审批标记为模拟：本界面不提供决定入口。
      </p>

      <div
        v-if="submission"
        class="mt-3 rounded-md border p-3 text-sm"
        :class="{
          'border-warning/40 bg-warning-soft': submission.phase === 'unknown',
          'border-danger/40 bg-danger-soft': submission.phase === 'rejected',
          'border-success/40 bg-success-soft': submission.phase === 'accepted',
        }"
      >
        <p v-if="submission.phase === 'sending'" class="flex items-center gap-2 text-muted-foreground" role="status">
          <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
          正在提交{{ approvalDecisionCopy(submission.decision) }}决定…
        </p>
        <template v-else-if="submission.phase === 'accepted'">
          <p class="font-medium">
            本次提交已确认：{{ approvalDecisionCopy(submission.decision) }} · 审批版本 v{{ acceptedVersion }}
          </p>
          <p class="mt-1 text-xs leading-relaxed">
            这是提交时服务端返回的确定结果；之后的读取只显示当前状态，不会改变这次结果。
            <template v-if="submission.decision === 'approve'">
              只创建本地模拟绑定任务，不会向任何下游实例发起真实请求，也不表示真实绑定已生效。
            </template>
            <template v-else>
              服务端没有创建模拟绑定任务，也不会发起真实下游请求。
            </template>
          </p>
          <p v-if="currentDiffersFromAccepted" class="mt-1 text-xs text-muted-foreground">
            当前服务端状态已是 v{{ view.version }} · {{ approvalDecisionCopy(view.decision) }}；
            上面的 v{{ acceptedVersion }} 仍是本次提交的确定结果。
          </p>
          <div class="mt-2">
            <Button variant="outline" size="sm" type="button" :disabled="busy" @click="requestLoad">
              刷新当前审批状态
            </Button>
          </div>
        </template>
        <template v-else-if="submission.phase === 'rejected'">
          <p class="font-medium">{{ submissionCopy?.title ?? '服务端拒绝了这次审批决定' }}</p>
          <p class="mt-1 text-xs leading-relaxed">{{ submissionCopy?.detail }}</p>
          <p class="mt-1 text-xs text-muted-foreground">
            这是服务端的确定拒绝：没有写入决定，也没有创建模拟绑定任务；403 不会结束当前会话。
          </p>
          <p v-if="submission.reverified" class="mt-1 text-xs text-muted-foreground">
            已重新读取服务端当前状态；如仍显示未决定且你有权限，可重新确认。
          </p>
          <div class="mt-2">
            <Button variant="outline" size="sm" type="button" :disabled="busy" @click="requestLoad">
              重新读取审批状态
            </Button>
          </div>
        </template>
        <template v-else-if="submission.phase === 'unknown'">
          <p class="font-medium">暂未收到审批回执：结果未知</p>
          <p class="mt-1 text-xs leading-relaxed">
            网络、超时、5xx 或响应不匹配都可能出现这种情况。下面的重新读取只显示服务端当前状态，
            不能证明本次提交已被接受。
            <template v-if="submission.reverified">
              已重新读取服务端当前状态；如果仍未决定且你有权限，可以再次确认。
            </template>
            <template v-else>请在重新读取确认前不要重复提交。</template>
          </p>
          <div class="mt-2">
            <Button variant="outline" size="sm" type="button" :disabled="busy" @click="requestLoad">
              重新读取审批状态
            </Button>
          </div>
        </template>
      </div>

      <div v-if="task" class="mt-3 rounded-md border bg-card/60 p-3">
        <p class="text-sm font-medium">最近模拟绑定任务（历史回读）</p>
        <p class="mt-0.5 text-xs text-muted-foreground">
          记录于审批版本 v{{ task.approval_version }}，可能早于当前版本；不代表真实下游绑定或外部调度结果。
        </p>
        <dl class="mt-2 grid gap-1 text-xs sm:grid-cols-[6rem_minmax(0,1fr)]">
          <dt class="text-muted-foreground">状态</dt>
          <dd>{{ task.statusText }}</dd>
          <dt class="text-muted-foreground">尝试次数</dt>
          <dd class="tabular-nums">{{ task.attempts }}</dd>
          <dt v-if="task.reason" class="text-muted-foreground">原因</dt>
          <dd v-if="task.reason">{{ task.reason }}</dd>
        </dl>
      </div>

      <details
        v-if="view.audit.length > 0 || view.binding_audit.length > 0"
        class="mt-3 rounded-md border bg-card/60 p-3"
      >
        <summary class="cursor-pointer text-sm font-medium">
          <ClipboardList class="mr-1 inline size-4" aria-hidden="true" />
          历史审计回读（{{ view.audit.length + view.binding_audit.length }} 条）
        </summary>
        <p class="mt-1 text-xs text-muted-foreground">
          只显示服务端白名单字段；历史记录不代表本次提交成功，也不含请求或凭据原文。
        </p>

        <ul v-if="view.audit.length" class="mt-2 grid gap-2">
          <li
            v-for="(entry, index) in view.audit"
            :key="`audit-${entry.approval_version}-${entry.event}-${index}`"
            class="rounded border border-border/70 bg-card/60 p-2 text-xs"
          >
            <p class="font-medium">审批事件 · {{ approvalEventCopy(entry.event) }}</p>
            <dl class="mt-1 grid gap-0.5 sm:grid-cols-[6rem_minmax(0,1fr)]">
              <template v-for="line in approvalAuditReferenceLines(entry)" :key="line.label">
                <dt class="text-muted-foreground">{{ line.label }}</dt>
                <dd>{{ line.value }}</dd>
              </template>
              <template v-for="line in approvalAuditDetailLines(entry.details)" :key="`detail-${line.label}`">
                <dt class="text-muted-foreground">{{ line.label }}</dt>
                <dd>{{ line.value }}</dd>
              </template>
            </dl>
          </li>
        </ul>

        <ul v-if="view.binding_audit.length" class="mt-2 grid gap-2">
          <li
            v-for="(entry, index) in view.binding_audit"
            :key="`binding-${entry.binding_id}-${index}`"
            class="rounded border border-border/70 bg-card/60 p-2 text-xs"
          >
            <p class="font-medium">绑定审计 · {{ entry.state }}</p>
            <dl class="mt-1 grid gap-0.5 sm:grid-cols-[6rem_minmax(0,1fr)]">
              <template v-for="line in approvalBindingReferenceLines(entry)" :key="line.label">
                <dt class="text-muted-foreground">{{ line.label }}</dt>
                <dd class="break-all">{{ line.value }}</dd>
              </template>
            </dl>
          </li>
        </ul>
      </details>

      <div class="mt-3 border-t pt-3">
        <template v-if="view.decision === null">
          <div v-if="canSubmit" class="grid gap-2">
            <p class="text-xs leading-relaxed text-muted-foreground">
              提交前会复核任务、模型、目标与审批版本；按钮只是角色提示，实际授权与资格以服务端校验为准。
            </p>
            <div class="flex flex-wrap gap-2">
              <Button type="button" :disabled="busy" @click="openConfirm('approve')">
                批准（模拟）
              </Button>
              <Button variant="outline" type="button" :disabled="busy" @click="openConfirm('reject')">
                拒绝（模拟）
              </Button>
            </div>
          </div>
          <p v-else-if="blockedReason" class="text-xs leading-relaxed text-muted-foreground">
            {{ blockedReason }}
          </p>
        </template>
        <p v-else class="text-xs text-muted-foreground">
          该任务已有审批决定，不再提供新的决定入口。
        </p>
      </div>
    </template>

    <Dialog :open="confirmOpen" @update:open="!$event && closeConfirm()">
      <DialogContent>
        <div class="grid gap-4 p-5">
          <header class="grid gap-1">
            <DialogTitle>
              确认{{ approvalDecisionCopy(pendingDecision) }}（模拟）
            </DialogTitle>
            <DialogDescription>
              将只提交预期版本与决定；服务端会重新核对权限、当前事实与版本。不会发起真实下游请求。
            </DialogDescription>
          </header>

          <dl class="grid gap-1 rounded-md border bg-muted/40 p-3 text-sm sm:grid-cols-[6rem_minmax(0,1fr)]">
            <dt class="text-muted-foreground">任务</dt>
            <dd class="break-all font-mono text-xs">{{ job.id }}</dd>
            <dt class="text-muted-foreground">模型</dt>
            <dd class="break-all">{{ job.candidate.model_key }}</dd>
            <dt class="text-muted-foreground">目标</dt>
            <dd class="break-all">
              {{ target?.instance_id }}<span v-if="target?.group_id"> / {{ target.group_id }}</span>
            </dd>
            <dt class="text-muted-foreground">审批版本</dt>
            <dd class="tabular-nums">v{{ capturedVersion }}</dd>
            <dt class="text-muted-foreground">决定</dt>
            <dd>{{ approvalDecisionCopy(pendingDecision) }}</dd>
          </dl>

          <p v-if="raceMessage" class="text-xs text-danger">{{ raceMessage }}</p>

          <footer class="flex flex-wrap justify-end gap-2">
            <Button variant="ghost" type="button" @click="closeConfirm">取消</Button>
            <Button
              :variant="pendingDecision === 'reject' ? 'outline' : 'default'"
              type="button"
              :disabled="!canSubmit"
              @click="confirmDecision"
            >
              确认{{ approvalDecisionCopy(pendingDecision) }}
            </Button>
          </footer>
        </div>
      </DialogContent>
    </Dialog>
  </section>
</template>
