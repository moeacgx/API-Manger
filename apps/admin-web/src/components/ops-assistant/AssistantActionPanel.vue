<script setup lang="ts">
import { computed, onActivated, onDeactivated, ref, watch } from 'vue'
import { LoaderCircle, RefreshCw, ShieldAlert, ShieldCheck, TriangleAlert } from '@lucide/vue'
import type { OpsAgentApi } from '@/api/ops-agent'
import { OpsAgentApiError } from '@/api/ops-agent-contract'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { useAgentPreview } from '@/composables/useAgentPreview'
import AssistantApprovalDialog from './AssistantApprovalDialog.vue'
import {
  BINDING_COPY,
  RUN_EVENT_LABEL,
  describeAgentError,
  formatInstant,
  jobMatchCopy,
  runExpiredAt,
  runHeadline,
  runTone,
} from './agent-format'

// 对话旁的“操作预览”：显式选择已有资格任务 → 生成预览 → 提交审批 → 管理员明确批准/驳回。
// 聊天答复不是批准，咨询 selector 也不是任务凭证；这里只使用服务端返回的任务引用。
// 没有写权限时只显示真实只读状态，不渲染伪造任务或按钮。

const props = withDefaults(defineProps<{ role?: string; api?: OpsAgentApi }>(), { role: 'reader' })

const controller = useAgentPreview({ api: props.api })
const { candidates, selected, run, write } = controller

const admin = computed(() => props.role === 'administrator')
const dialogOpen = ref(false)
const busy = computed(() => write.value.phase === 'loading')
const halted = computed(() => write.value.phase === 'unknown')
const expired = computed(() => (run.value === null ? false : runExpiredAt(run.value)))
const errorCopy = computed(() => describeAgentError(write.value.error))

const selectedJob = computed(() => selected.value)
const tags = computed(() => selectedJob.value?.confirmedTags ?? [])

const steps = computed(() => {
  const current = run.value
  if (current === null) return []
  const kinds = new Set(current.events.map((event) => event.kind))
  return [
    { label: '预览', done: true },
    { label: '提交审批', done: kinds.has('submitted') || current.status !== 'previewed' },
    { label: '审批', done: current.status === 'queued' || current.status === 'rejected' || kinds.has('approved') || kinds.has('rejected') },
    { label: '模拟绑定', done: current.bindingStatus !== null },
  ]
})

const canPreview = computed(
  () => selectedJob.value !== null && run.value === null && !busy.value && !halted.value,
)
const canSubmit = computed(
  () =>
    run.value?.status === 'previewed' &&
    !expired.value &&
    write.value.notice !== 'expired' &&
    !busy.value &&
    !halted.value,
)
const canApproval = computed(
  () =>
    run.value?.status === 'awaiting_approval' &&
    !expired.value &&
    write.value.notice !== 'expired' &&
    !busy.value &&
    !halted.value,
)

function openDialog() {
  if (!canApproval.value || !admin.value) return
  dialogOpen.value = true
}

async function approve() {
  await controller.approve()
  if (run.value?.status === 'queued') dialogOpen.value = false
}

async function reject() {
  await controller.reject()
  if (run.value?.status === 'rejected') dialogOpen.value = false
}

function chooseAgain() {
  dialogOpen.value = false
  controller.clearSelection()
}

// 运行离开待审批状态后关闭对话框；结果只以服务端回执渲染。
watch(
  () => run.value?.status ?? null,
  (status) => {
    if (status !== 'awaiting_approval') dialogOpen.value = false
  },
)

let deactivatedOnce = false
onDeactivated(() => {
  deactivatedOnce = true
  dialogOpen.value = false
  controller.reset()
})
onActivated(() => {
  if (!deactivatedOnce) return
  deactivatedOnce = false
  void controller.loadCandidates()
})

const candidateError = computed(() =>
  candidates.value.error instanceof OpsAgentApiError && candidates.value.error.kind === 'forbidden'
    ? 'forbidden'
    : null,
)

function retryWrite() {
  const action = write.value.action
  if (action === 'preview') void controller.preview()
  else if (action === 'submit') void controller.submit()
  else if (action === 'approve') void controller.approve()
  else if (action === 'reject') void controller.reject()
}
</script>

<template>
  <section
    class="min-w-0 space-y-3 rounded-lg border bg-card p-4"
    aria-labelledby="assistant-action-heading"
    data-testid="agent-action-panel"
  >
    <div class="flex flex-wrap items-center justify-between gap-2">
      <h2 id="assistant-action-heading" class="text-sm font-semibold">操作预览</h2>
      <Badge variant="neutral">仅已有待确认任务</Badge>
    </div>
    <details class="text-[11px] text-muted-foreground">
      <summary class="cursor-pointer hover:text-foreground">这一步会做什么？</summary>
      <p class="mt-1 leading-5">
        预览只展示对象、匹配字段和影响范围；提交后仍需管理员明确批准或驳回。
        批准只会创建模拟绑定队列任务，不直接改规则、标签、目录组或通道。
      </p>
    </details>

    <p v-if="candidates.phase === 'loading'" role="status" class="flex items-center gap-2 text-sm text-muted-foreground" data-testid="agent-candidates-loading">
      <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
      正在读取可审批任务…
    </p>

    <Alert
      v-else-if="candidates.phase === 'error'"
      :variant="candidateError === 'forbidden' ? 'destructive' : 'warning'"
      data-testid="agent-candidates-error"
    >
      <ShieldAlert v-if="candidateError === 'forbidden'" class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
      <TriangleAlert v-else class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
      <div class="grid min-w-0 gap-1">
        <AlertTitle>{{ describeAgentError(candidates.error).title }}</AlertTitle>
        <AlertDescription>
          {{ describeAgentError(candidates.error).detail }}
          <template v-if="candidateError === 'forbidden'">这里的受限只影响审批，不影响上方问答。</template>
        </AlertDescription>
        <div v-if="describeAgentError(candidates.error).retryable" class="mt-2">
          <Button variant="outline" size="sm" @click="controller.loadCandidates()">
            <RefreshCw aria-hidden="true" />
            重新读取任务
          </Button>
        </div>
      </div>
    </Alert>

    <template v-else-if="candidates.phase === 'ready'">
      <p v-if="candidates.items.length === 0" class="rounded-md border border-dashed p-3 text-sm text-muted-foreground" data-testid="agent-candidates-empty">
        当前没有已通过试测、仍待确认的任务。这里不会生成任务，也不会执行任何写入。
      </p>
      <div v-else class="space-y-2" data-testid="agent-candidates">
        <p class="text-xs text-muted-foreground">选择一条任务（单选）：</p>
        <ul class="max-h-64 space-y-1.5 overflow-y-auto pr-1">
          <li v-for="job in candidates.items" :key="job.jobId">
            <button
              type="button"
              class="flex min-h-11 w-full min-w-0 flex-col items-start rounded-md border bg-background px-3 py-2 text-left text-xs transition-colors hover:bg-accent focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
              :class="selected?.jobId === job.jobId ? 'border-primary bg-accent' : ''"
              :aria-pressed="selected?.jobId === job.jobId ? 'true' : 'false'"
              :data-job="job.jobId"
              data-testid="agent-candidate"
              @click="controller.select(job.jobId)"
            >
              <span class="w-full truncate font-medium">{{ job.modelKey }}</span>
              <span class="w-full truncate text-muted-foreground">{{ job.ruleId }} · v{{ job.ruleVersion }} → {{ job.targetGroup }}</span>
            </button>
          </li>
        </ul>
        <p v-if="candidates.truncated" class="text-[11px] text-muted-foreground">只显示最近 20 条；仍有更多任务未列出。</p>
        <Button variant="ghost" size="sm" :disabled="busy" @click="controller.loadCandidates()">
          <RefreshCw aria-hidden="true" />
          重新读取
        </Button>
      </div>
    </template>

    <div v-if="selectedJob" class="space-y-3 border-t pt-3" data-testid="agent-selected">
      <dl class="grid gap-1.5 text-xs sm:grid-cols-[5.5rem_minmax(0,1fr)]">
        <dt class="text-muted-foreground">对象</dt>
        <dd class="font-medium break-all">{{ selectedJob.modelKey }}</dd>
        <dt class="text-muted-foreground">规则</dt>
        <dd class="break-all">{{ selectedJob.ruleId }} · v{{ selectedJob.ruleVersion }} · 方案 v{{ selectedJob.planVersion }}</dd>
        <dt class="text-muted-foreground">目标</dt>
        <dd class="break-all">{{ selectedJob.targetInstance }} / {{ selectedJob.targetGroup }}</dd>
        <dt class="text-muted-foreground">确认标签</dt>
        <dd class="flex flex-wrap gap-1">
          <span v-if="tags.length === 0" class="text-muted-foreground">未报告</span>
          <span v-for="tag in tags" :key="tag" class="rounded border bg-muted px-1.5 py-0.5">{{ tag }}</span>
        </dd>
        <dt class="text-muted-foreground">线路</dt>
        <dd class="break-all">{{ selectedJob.lineId }} · 实例 {{ selectedJob.instanceId }}</dd>
      </dl>
      <details class="text-[11px] text-muted-foreground">
        <summary class="cursor-pointer hover:text-foreground">为什么匹配</summary>
        <p class="mt-1 leading-5">{{ jobMatchCopy(selectedJob) }}</p>
      </details>
    </div>

    <template v-if="run">
      <div class="space-y-2 border-t pt-3" data-testid="agent-run">
        <div class="flex flex-wrap items-center gap-2">
          <Badge :variant="runTone(run)" data-testid="agent-status">{{ runHeadline(run) }}</Badge>
          <span class="text-xs text-muted-foreground">运行 {{ run.id }} · r{{ run.revision }}</span>
        </div>
        <p class="text-xs text-muted-foreground" data-testid="agent-expiry">
          服务端有效期至 <time :datetime="run.expiresAt">{{ formatInstant(run.expiresAt) }}</time>
        </p>
        <p v-if="expired" class="text-xs text-warning" data-testid="agent-expired">
          按本机时间已到期，不能提交或批准；服务端仍会独立裁决。可以重新生成预览。
        </p>
        <Button
          v-if="expired && (run.status === 'previewed' || run.status === 'awaiting_approval')"
          type="button"
          variant="outline"
          size="sm"
          :disabled="busy || halted"
          @click="controller.preview()"
        >重新生成预览</Button>
        <ol v-if="steps.length > 0" class="flex flex-wrap gap-1.5" aria-label="运行阶段">
          <li
            v-for="step in steps"
            :key="step.label"
            class="rounded-md border px-2 py-0.5 text-[11px]"
            :class="step.done ? 'border-primary/40 bg-accent text-accent-foreground' : 'text-muted-foreground'"
          >
            {{ step.label }}{{ step.done ? ' · 已完成' : ' · 未完成' }}
          </li>
        </ol>
        <p v-if="run.bindingStatus" class="text-xs leading-relaxed text-muted-foreground" data-testid="agent-binding">
          {{ BINDING_COPY[run.bindingStatus].detail }}
        </p>
        <p v-if="run.approvalVersion !== null" class="text-xs text-muted-foreground" data-testid="agent-approval-version">
          原审批版本 v{{ run.approvalVersion }} · 人工主体与业务版本由服务端审计关联。
        </p>
        <ul v-if="run.events.length > 0" class="space-y-1 text-[11px] text-muted-foreground" aria-label="运行事件">
          <li v-for="event in run.events" :key="event.kind + event.at">
            {{ RUN_EVENT_LABEL[event.kind] }} · <time :datetime="event.at">{{ formatInstant(event.at) }}</time>
          </li>
        </ul>
      </div>
    </template>

    <Alert v-if="write.notice === 'unknown'" variant="warning" data-testid="agent-unknown">
      <TriangleAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
      <div class="grid min-w-0 gap-1">
        <AlertTitle>{{ errorCopy.title }}</AlertTitle>
        <AlertDescription>{{ errorCopy.detail }}</AlertDescription>
        <div class="mt-2 flex flex-wrap gap-2">
          <Button variant="outline" size="sm" data-testid="agent-reconcile" @click="controller.reconcile()">
            读取运行历史核对
          </Button>
          <Button variant="ghost" size="sm" @click="chooseAgain">放弃这次结果并重新选择</Button>
        </div>
      </div>
    </Alert>
    <Alert
      v-else-if="write.notice === 'expired' || write.notice === 'context_changed'"
      variant="warning"
      data-testid="agent-stale"
    >
      <TriangleAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
      <div class="grid min-w-0 gap-1">
        <AlertTitle>{{ errorCopy.title }}</AlertTitle>
        <AlertDescription>{{ errorCopy.detail }}</AlertDescription>
        <div class="mt-2 flex flex-wrap gap-2">
          <Button variant="outline" size="sm" @click="chooseAgain">重新选择任务</Button>
          <Button
            v-if="selectedJob"
            variant="ghost"
            size="sm"
            :disabled="busy"
            @click="controller.preview()"
          >重新生成预览</Button>
        </div>
      </div>
    </Alert>
    <Alert v-else-if="write.notice === 'forbidden'" variant="destructive" data-testid="agent-forbidden">
      <ShieldAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
      <div class="grid min-w-0 gap-1">
        <AlertTitle>{{ errorCopy.title }}</AlertTitle>
        <AlertDescription>{{ errorCopy.detail }}</AlertDescription>
      </div>
    </Alert>
    <Alert v-else-if="write.phase === 'error'" variant="warning" data-testid="agent-write-error">
      <TriangleAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
      <div class="grid min-w-0 gap-1">
        <AlertTitle>{{ errorCopy.title }}</AlertTitle>
        <AlertDescription>{{ errorCopy.detail }}</AlertDescription>
        <div v-if="errorCopy.retryable" class="mt-2">
          <Button variant="outline" size="sm" :disabled="busy" @click="retryWrite">重试这次操作</Button>
        </div>
      </div>
    </Alert>

    <div class="flex flex-wrap items-center gap-2 border-t pt-3">
      <Button
        v-if="run === null && (candidates.items.length > 0 || selectedJob !== null)"
        type="button"
        :disabled="!canPreview"
        data-testid="agent-preview-button"
        @click="controller.preview()"
      >
        <LoaderCircle v-if="busy && write.action === 'preview'" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
        生成预览
      </Button>
      <Button v-else-if="run !== null && run.status === 'previewed'" type="button" :disabled="!canSubmit" data-testid="agent-submit-button" @click="controller.submit()">
        <LoaderCircle v-if="busy && write.action === 'submit'" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
        提交审批
      </Button>
      <template v-else-if="run !== null && run.status === 'awaiting_approval'">
        <Button v-if="admin" type="button" :disabled="!canApproval" data-testid="agent-approval-button" @click="openDialog">
          <ShieldCheck aria-hidden="true" />
          管理员审批
        </Button>
        <p v-else class="text-xs text-muted-foreground" data-testid="agent-waiting">
          等待管理员审批；当前角色没有批准或驳回入口，服务端仍会独立裁决。
        </p>
      </template>
      <Button
        v-else-if="run !== null && (run.status === 'rejected' || run.status === 'expired')"
        type="button"
        variant="outline"
        data-testid="agent-choose-again"
        @click="chooseAgain"
      >重新选择任务</Button>
      <p v-if="!selectedJob && run === null" class="text-xs text-muted-foreground">先选择上方一条任务。</p>
    </div>

    <p class="text-[11px] leading-5 text-muted-foreground">
      未经管理员批准不会进入执行；聊天答复与下方问答都不构成批准。
    </p>

    <AssistantApprovalDialog
      :open="dialogOpen"
      :run="run"
      :pending="busy"
      @update:open="dialogOpen = $event"
      @approve="approve"
      @reject="reject"
    />
  </section>
</template>
