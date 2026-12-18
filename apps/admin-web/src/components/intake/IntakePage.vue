<script setup lang="ts">
import { usePersonal } from '@/composables/usePersonal'
import { computed, nextTick, ref, watch } from 'vue'
import {
  ClipboardList,
  KeyRound,
  ListChecks,
  LoaderCircle,
  Plus,
  ShieldCheck,
  TriangleAlert,
  X,
} from '@lucide/vue'
import type { CreateRuleInput, IntakeApi, IntakeRule } from '@/api/intake'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { HelpTip } from '@/components/ui/help'
import { Input } from '@/components/ui/input'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { useCatalog } from '@/composables/useCatalog'
import { useIntake, type IntakeTab } from '@/composables/useIntake'
import { describeIntakeError } from '@/lib/intake-error'
import IntakeExecutionPanel from './IntakeExecutionPanel.vue'
import IntakeQueueFilters from './IntakeQueueFilters.vue'
import IntakeQueueTable from './IntakeQueueTable.vue'
import IntakeRulesPanel from './IntakeRulesPanel.vue'
import JobApprovalPanel from './JobApprovalPanel.vue'
import JobRounds from './JobRounds.vue'
import RuleEditorDialog from './RuleEditorDialog.vue'
import TrialStage from './TrialStage.vue'
import RulePreviewDialog from './RulePreviewDialog.vue'
import { jobGroupName, jobModelName, jobSiteName } from '@/lib/intake-format'

// 身份来自同源会话 cookie：本页只在已通过会话校验的工作台里挂载，不自带任何凭据输入。
// api 仅供组件测试注入；生产里始终使用同源客户端。
// role 只是审批入口的界面提示，实际授权与资格由服务端校验。
// focusJobId + focusNonce：运营首页待办精确直达时传入，用来切到试测队列并展开该任务。
const props = defineProps<{
  api?: IntakeApi
  role?: string | null
  focusJobId?: string | null
  focusNonce?: number
}>()

// 规则需要稳定标签与用途分类，复用目录的只读查询。
const catalog = useCatalog({ autoLoad: false })

const categoryOf = (tagKey: string) =>
  catalog.tags.value.items.find((tag) => tag.key === tagKey)?.category_key ?? null

// 规则表单需要标签目录：随页面一起读取（失败时规则页仍可用，标签下拉为空）。
void catalog.retryTags()

const intake = useIntake({
  api: props.api,
  categoryOf,
})

const {
  view,
  rules,
  jobs,
  preview,
  jobDetail,
  detailLoadingId,
  detailError,
  notice,
  mutating,
  rulesByPurpose,
  queueSites,
  hasQueueFilters,
  setTab,
  setPurpose,
  setRuleFilter,
  setSiteFilter,
  setStatusFilter,
  setSourceFilter,
  clearQueueFilters,
  setPage,
  reload,
  openPreview,
  closePreview,
  setPreviewPage,
  loadJob,
  approvalByJob,
  approvalCandidateId,
  loadApproval,
  decideApproval,
  createRule,
  saveRule,
  toggleRule,
  enqueueAttempt,
  sendEnqueue,
  replayEnqueue,
  startNewReview,
  dismissEnqueueAttempt,
  execution,
  setExecutionPage,
  retryExecutionItems,
  resumeExecutionPolling,
  pauseExecutionPolling,
  closeExecution,
  dismissNotice,
} = intake

const editorOpen = ref(false)
const editingRule = ref<IntakeRule | null>(null)
const editorError = ref<string | null>(null)
const confirmRule = ref<IntakeRule | null>(null)
/** 展开的任务；收起时保留已载入的证据，不重复请求。 */
const expandedId = ref<string | null>(null)

const tagOptions = computed(() =>
  catalog.tags.value.items.filter((tag) => tag.active).map((tag) => ({ key: tag.key, name: tag.name })),
)

// 紧凑状态概览：规则接口不分页，队列按筛选与分页读取；
// 因此队列数只标注“当前筛选/本页”，不把当前结果当成全局总数。
const ruleCount = computed(() => (rules.value.phase === 'ready' ? rules.value.items.length : null))
const queueTotal = computed(() => (jobs.value.phase === 'ready' ? jobs.value.total : null))
const pageCounts = computed(() => {
  const counts = { queued: 0, pending: 0, failed: 0 }
  if (jobs.value.phase !== 'ready') return counts
  for (const job of jobs.value.items) {
    if (job.status === 'queued') counts.queued += 1
    else if (job.status === 'passed_pending_confirmation') counts.pending += 1
    else if (job.status === 'failed') counts.failed += 1
  }
  return counts
})
const queueHint = computed(() => {
  if (jobs.value.phase !== 'ready') return '尚未读取'
  return `本页 ${jobs.value.items.length} 条 · 第 ${jobs.value.page} 页`
})

function onTab(value: string | number) {
  if (typeof value === 'string') setTab(value as IntakeTab)
}

function openCreate() {
  editingRule.value = null
  editorError.value = null
  editorOpen.value = true
}

function openEdit(rule: IntakeRule) {
  editingRule.value = rule
  editorError.value = null
  editorOpen.value = true
}

async function submitEditor(payload: { input: CreateRuleInput; expectedVersion: number | null; enabled: boolean }) {
  editorError.value = null
  const result =
    payload.expectedVersion === null || editingRule.value === null
      ? await createRule(payload.input)
      : await saveRule(editingRule.value.id, payload.expectedVersion, {
          ...payload.input,
          enabled: payload.enabled,
        })
  if (result.ok) {
    editorOpen.value = false
    editingRule.value = null
    return
  }
  editorError.value = describeIntakeError(result.error).detail
}

async function submitToggle(rule: IntakeRule) {
  await toggleRule(rule)
}

/** 同一规则版本已有的回执；关闭对话框后重开也仍然可见。 */
const confirmAttempt = computed(() => {
  const rule = confirmRule.value
  const attempt = enqueueAttempt.value
  if (!rule || !attempt) return null
  return attempt.ruleId === rule.id && attempt.ruleVersion === rule.version ? attempt : null
})

const confirmPhase = computed(() => confirmAttempt.value?.phase ?? 'idle')

const confirmErrorCopy = computed(() => {
  const error = confirmAttempt.value?.error
  return error ? describeIntakeError(error) : null
})

function openConfirm(rule: IntakeRule) {
  confirmRule.value = rule
}

const focusPending = ref(false)

/**
 * 可聚焦跳转：切到队列后等面板真正挂载（页签内容解除 hidden）再聚焦标题。
 * 用 post flush 的 watch 而不是固定拍数，避免时序依赖。
 */
function tryFocusExecution() {
  if (!focusPending.value || view.value.tab !== 'queue') return
  const title = document.getElementById('execution-title')
  if (!title) return
  title.focus()
  focusPending.value = false
}

watch(
  [() => view.value.tab, () => execution.value?.execution.id, () => execution.value?.items.phase],
  tryFocusExecution,
  { flush: 'post' },
)

async function focusExecutionProgress() {
  focusPending.value = true
  setTab('queue')
  confirmRule.value = null
  await nextTick()
  // 对话框关闭时 Reka 会把焦点还给触发按钮；放到宏任务后再聚焦，
  // 避免被这次焦点还原覆盖。
  setTimeout(tryFocusExecution, 0)
}

async function confirmEnqueue() {
  const rule = confirmRule.value
  if (!rule || mutating.value) return
  const result = await sendEnqueue(rule)
  if (result.ok) await focusExecutionProgress()
}

/** 丢失回执后的默认恢复：用原规则 ID/版本和同一请求键查询重放。 */
async function replayReceipt() {
  const rule = confirmRule.value
  if (!rule || mutating.value) return
  const result = await replayEnqueue(rule)
  if (result.ok) await focusExecutionProgress()
}

/** 只有管理员明确要求重新复核时才换新键。 */
async function startNewReviewNow() {
  const rule = confirmRule.value
  if (!rule || mutating.value) return
  const result = await startNewReview(rule)
  if (result.ok) await focusExecutionProgress()
}

function closeConfirm() {
  const phase = confirmAttempt.value?.phase
  // 明确拒绝或已受理时丢弃回执；结果暂不明时保留，重开仍是同一请求键。
  if (phase === 'accepted' || phase === 'rejected') dismissEnqueueAttempt()
  confirmRule.value = null
}

function goToExecution() {
  void focusExecutionProgress()
}

function onToggleRow(id: string) {
  if (expandedId.value === id) {
    expandedId.value = null
    return
  }
  expandedId.value = id
  if (!jobDetail.value[id]) void loadJob(id)
}

function onRetryDetail(id: string) {
  void loadJob(id)
}

// ---- 运营首页待办精确直达 ----
// 目标任务在当前队列分页里就原地展开；不在当前分页时，用同一授权 GET 显示它的精确详情，
// 不切换筛选、不猜另一条任务，也不自动审批。

const focusOutsideId = ref<string | null>(null)
let pendingFocusId: string | null = null

const focusDetail = computed(() =>
  focusOutsideId.value ? (jobDetail.value[focusOutsideId.value] ?? null) : null,
)
const focusMismatch = computed(
  () => focusDetail.value !== null && focusDetail.value.id !== focusOutsideId.value,
)
const focusJob = computed(() => (focusMismatch.value ? null : focusDetail.value))
const focusApproval = computed(() =>
  focusOutsideId.value ? (approvalByJob.value[focusOutsideId.value] ?? null) : null,
)
const focusCanDecide = computed(
  () => focusOutsideId.value !== null && approvalCandidateId.value === focusOutsideId.value,
)

function evaluateFocus() {
  const id = pendingFocusId
  if (!id) return
  // 队列还没就绪：先按精确 ID 读取详情，等就绪后再判断是否在列表里。
  if (jobs.value.phase === 'error') {
    focusOutsideId.value = id
    void loadJob(id)
    return
  }
  if (jobs.value.phase !== 'ready') {
    void loadJob(id)
    return
  }
  const inList = jobs.value.items.some((job) => job.id === id)
  if (inList) {
    focusOutsideId.value = null
    expandedId.value = id
    if (!jobDetail.value[id]) void loadJob(id)
    return
  }
  // 不在当前分页：保留精确详情面板，不跳转到其他任务。
  expandedId.value = null
  focusOutsideId.value = id
  void loadJob(id)
}

watch(
  [() => props.focusJobId, () => props.focusNonce],
  ([jobId]) => {
    if (!jobId) {
      pendingFocusId = null
      focusOutsideId.value = null
      return
    }
    pendingFocusId = jobId
    setTab('queue')
    evaluateFocus()
  },
  { immediate: true },
)

// 队列首次就绪时再判定一次：详情读取可能早于队列加载完成。
watch(
  () => jobs.value.phase === 'ready',
  (ready) => {
    if (ready) evaluateFocus()
  },
)
const personal = usePersonal()
</script>

<template>
  <section aria-label="渠道入库" class="space-y-5">
    <div class="flex flex-wrap items-start justify-between gap-4">
      <div class="flex min-w-0 flex-wrap items-center gap-2">
        <p class="text-[11px] text-muted-foreground">当前只有模拟执行器，不会自动绑定或同步</p>
        <HelpTip label="入库口径与执行边界">
          <p v-if="personal">按用途和目标分组浏览规则。预览只读；入队和执行前会复核资格与目标冲突。</p>
          <p v-else>规则按用途分类，再按目标实例浏览。预览只读；入队和执行前会复核资格与目标冲突。</p>
          <p class="mt-1.5">
            当前只有模拟执行器；达标项显示为「模拟测试达标 · 待管理员确认」，不会自动绑定或同步。
            复核范围包括收录、授权、上架、倍率、标签与目标冲突。
          </p>
        </HelpTip>
      </div>
      <div class="flex flex-wrap gap-2">
        <Button variant="outline" :disabled="mutating" @click="reload()">
          <LoaderCircle v-if="mutating" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
          刷新
        </Button>
        <Button :disabled="mutating" @click="openCreate">
          <Plus aria-hidden="true" />
          新建规则
        </Button>
      </div>
    </div>

    <!-- 概览只回答“现在手上有多少”：规则接口整表读取，队列按当前筛选分页。 -->
    <div
      class="grid grid-cols-3 gap-1.5 sm:grid-cols-5"
      data-testid="intake-overview"
      aria-label="入库状态概览（当前读取范围）"
    >
      <div class="min-w-0 rounded-md border bg-card px-2.5 py-1.5" data-stat="rules" title="规则接口整表读取">
        <p class="text-[11px] text-muted-foreground">已读取规则</p>
        <p class="text-base font-semibold tabular-nums">{{ ruleCount ?? '—' }}</p>
      </div>
      <div class="min-w-0 rounded-md border bg-card px-2.5 py-1.5" data-stat="queue">
        <p class="text-[11px] text-muted-foreground">当前筛选队列</p>
        <p class="flex flex-wrap items-baseline gap-x-1.5">
          <span class="text-base font-semibold tabular-nums">{{ queueTotal ?? '—' }}</span>
          <span class="text-[10px] leading-4 text-muted-foreground">{{ queueHint }}</span>
        </p>
      </div>
      <div class="min-w-0 rounded-md border bg-card px-2.5 py-1.5" data-stat="queued" title="只统计当前页">
        <p class="text-[11px] text-muted-foreground">本页排队中</p>
        <p class="text-base font-semibold tabular-nums">{{ pageCounts.queued }}</p>
      </div>
      <div class="min-w-0 rounded-md border border-success/30 bg-success-soft px-2.5 py-1.5" data-stat="pending" title="模拟达标不等于已同步">
        <p class="text-[11px] text-success">本页待确认</p>
        <p class="text-base font-semibold tabular-nums text-success">{{ pageCounts.pending }}</p>
      </div>
      <div class="min-w-0 rounded-md border border-danger/30 bg-danger-soft px-2.5 py-1.5" data-stat="failed" title="原因见任务详情">
        <p class="text-[11px] text-danger">本页未通过</p>
        <p class="text-base font-semibold tabular-nums text-danger">{{ pageCounts.failed }}</p>
      </div>
    </div>

    <Alert v-if="notice" :variant="notice.tone === 'error' ? 'destructive' : 'default'">
      <TriangleAlert
        v-if="notice.tone !== 'success'"
        class="mt-0.5 size-5 shrink-0"
        :class="notice.tone === 'error' ? 'text-danger' : 'text-warning'"
        aria-hidden="true"
      />
      <ShieldCheck v-else class="mt-0.5 size-5 shrink-0 text-success" aria-hidden="true" />
      <div class="flex min-w-0 flex-1 items-start justify-between gap-2">
        <AlertDescription>{{ notice.text }}</AlertDescription>
        <Button variant="ghost" size="sm" aria-label="关闭提示" @click="dismissNotice()">
          <X aria-hidden="true" />
        </Button>
      </div>
    </Alert>

    <Tabs :model-value="view.tab" @update:model-value="onTab">
      <TabsList aria-label="入库视图">
        <TabsTrigger value="rules">
          <ListChecks aria-hidden="true" />
          规则与预览
        </TabsTrigger>
        <TabsTrigger value="queue">
          <ClipboardList aria-hidden="true" />
          试测队列
        </TabsTrigger>
      </TabsList>

      <TabsContent value="rules" class="mt-4">
        <details class="mb-3 rounded-lg border bg-card p-3 text-sm">
          <summary class="cursor-pointer font-medium">试测流程</summary>
          <TrialStage :rules="rules.items" />
        </details>
        <IntakeRulesPanel
          :state="rules"
          :groups="rulesByPurpose"
          :purpose-key="view.purposeKey"
          :busy="mutating"
          @purpose="setPurpose"
          @preview="openPreview"
          @edit="openEdit"
          @toggle="submitToggle"
          @enqueue="openConfirm"
          @retry="reload()"
        />
      </TabsContent>

      <TabsContent value="queue" class="mt-4 space-y-3">
        <IntakeExecutionPanel
          v-if="execution"
          :view="execution"
          @retry="retryExecutionItems()"
          @pause="pauseExecutionPolling()"
          @resume="resumeExecutionPolling"
          @close="closeExecution"
          @page="execution && setExecutionPage(execution.execution.id, $event)"
        />
        <div v-if="focusOutsideId" class="rounded-lg border bg-card p-3" data-testid="intake-focus-detail">
          <div class="flex flex-wrap items-center justify-between gap-2">
            <p class="text-sm font-medium">按任务 ID 定位</p>
            <span class="text-xs text-muted-foreground">任务 {{ focusOutsideId }}</span>
          </div>
          <p class="mt-1 text-xs leading-relaxed text-muted-foreground">
            此任务位于其他分页。
          </p>
          <p
            v-if="detailLoadingId === focusOutsideId"
            role="status"
            class="mt-2 flex items-center gap-2 text-sm text-muted-foreground"
          >
            <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
            正在读取任务详情…
          </p>
          <div
            v-else-if="focusMismatch"
            class="mt-2 text-sm text-muted-foreground"
            data-state="focus-mismatch"
          >
            任务详情与所选任务不一致，已按无法核对处理。
          </div>
          <template v-else-if="focusJob">
            <p class="mt-2 text-sm font-medium">
              {{ jobModelName(focusJob) }} · {{ jobSiteName(focusJob) }} · {{ jobGroupName(focusJob) }}
            </p>
            <JobRounds :job="focusJob" :loading="false" :error="null" @retry="loadJob(focusOutsideId!)" />
            <JobApprovalPanel
              v-if="focusJob.source === 'rule'"
              :job="focusJob"
              :state="focusApproval"
              :can-decide="focusCanDecide"
              :role-hint="props.role ?? null"
              @load="loadApproval(focusOutsideId!)"
              @decide="(decision, version) => decideApproval(focusOutsideId!, decision, version)"
            />
          </template>
          <div v-else-if="detailError" class="mt-2 flex items-center gap-2 text-sm text-muted-foreground">
            暂时读不到该任务详情。
            <Button variant="outline" size="sm" @click="loadJob(focusOutsideId!)">重试</Button>
          </div>
        </div>
        <IntakeQueueFilters
          :rules="rules.items"
          :sites="queueSites"
          :rule-id="view.ruleId"
          :site-id="view.siteId"
          :status="view.status"
          :source="view.source"
                    @rule="setRuleFilter"
          @site="setSiteFilter"
          @status="setStatusFilter"
          @source="setSourceFilter"
          @clear="clearQueueFilters"
        />
        <IntakeQueueTable
          :state="jobs"
          :expanded-id="expandedId"
          :details="jobDetail"
          :detail-loading-id="detailLoadingId"
          :detail-error="detailError"
          :has-filters="hasQueueFilters"
          :approvals="approvalByJob"
          :approval-candidate-id="approvalCandidateId"
          :role-hint="props.role ?? null"
          @toggle="onToggleRow"
          @retry="reload()"
          @retry-detail="onRetryDetail"
          @clear-filters="clearQueueFilters"
          @load-approval="loadApproval"
          @decide-approval="(id, decision, version) => decideApproval(id, decision, version)"
        />
        <nav
          v-if="jobs.phase === 'ready' && jobs.total > jobs.limit"
          class="flex flex-wrap items-center justify-between gap-2 text-sm"
          aria-label="队列分页"
        >
          <p class="text-muted-foreground">共 {{ jobs.total }} 条，第 {{ jobs.page }} 页</p>
          <div class="flex gap-2">
            <Button variant="outline" size="sm" :disabled="jobs.page <= 1 || mutating" @click="setPage(jobs.page - 1)">
              上一页
            </Button>
            <Button
              variant="outline"
              size="sm"
              :disabled="jobs.page * jobs.limit >= jobs.total || mutating"
              @click="setPage(jobs.page + 1)"
            >
              下一页
            </Button>
          </div>
        </nav>
      </TabsContent>
    </Tabs>

    <RulePreviewDialog
      :open="preview.phase !== 'closed'"
      :state="preview"
      @update:open="!$event && closePreview()"
      @retry="openPreview"
      @page="preview.phase === 'closed' ? undefined : setPreviewPage(preview.ruleId, $event)"
    />

    <RuleEditorDialog
      v-model:open="editorOpen"
      :rule="editingRule"
      :tag-options="tagOptions"
      :submitting="mutating"
      :error-text="editorError"
      @submit="submitEditor"
    />

    <!-- 入队是写操作：先用产品内确认框复核规则版本与范围，不使用浏览器 confirm。 -->
    <Dialog :open="confirmRule !== null" @update:open="!$event && closeConfirm()">
      <DialogContent>
        <div class="grid gap-4 p-5">
          <header class="grid gap-1">
            <DialogTitle>按规则入队</DialogTitle>
            <DialogDescription>
              会为当前规则版本下、通过执行前复核的模型各创建一条独立任务。
              同一规则版本、线路和方案重复提交不会新建任务。
            </DialogDescription>
          </header>
          <div v-if="confirmRule" class="rounded-md border bg-muted/40 p-3 text-sm">
            <p class="font-medium">{{ confirmRule.name }} · v{{ confirmRule.version }}</p>
            <p class="text-xs text-muted-foreground">
              目标 {{ confirmRule.target.instance_id
              }}<span v-if="confirmRule.target.group_id"> / {{ confirmRule.target.group_id }}</span>
              · 方案 {{ confirmRule.plan.key }} v{{ confirmRule.plan.version }}
            </p>
          </div>

          <p
            v-if="confirmPhase === 'sending'"
            role="status"
            class="flex items-center gap-2 text-sm text-muted-foreground"
          >
            <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
            正在提交，等待受理回执…
          </p>

          <!-- 结果暂不明：不能断言未创建执行，默认恢复是同键查询重放。 -->
          <div
            v-else-if="confirmPhase === 'unknown'"
            class="rounded-md border border-warning/40 bg-warning-soft p-3 text-sm"
          >
            <p class="font-medium">暂未收到回执</p>
            <p class="mt-1 text-xs leading-relaxed">
              执行可能已被受理。请先用同一请求键查询重放；不要直接换新键，否则可能产生第二次执行。
            </p>
            <p v-if="confirmErrorCopy" class="mt-1 text-xs text-muted-foreground">
              {{ confirmErrorCopy.detail }}
            </p>
          </div>

          <div
            v-else-if="confirmPhase === 'rejected'"
            class="rounded-md border border-danger/40 bg-danger-soft p-3 text-sm"
          >
            <p class="font-medium">{{ confirmErrorCopy?.title }}</p>
            <p class="mt-1 text-xs leading-relaxed">{{ confirmErrorCopy?.detail }}</p>
            <p class="mt-1 text-xs text-muted-foreground">这是服务端的确定拒绝，没有创建执行。</p>
          </div>

          <div
            v-else-if="confirmPhase === 'accepted'"
            class="rounded-md border border-success/40 bg-success-soft p-3 text-sm"
          >
            <p class="font-medium">已受理，执行进度可在试测队列查看</p>
            <p class="mt-1 text-xs leading-relaxed">
              执行完成只表示遍历完范围，不代表模型通过；达标仍是待管理员确认。
            </p>
          </div>

          <footer class="flex flex-wrap justify-end gap-2">
            <Button variant="ghost" type="button" @click="closeConfirm">关闭</Button>

            <template v-if="confirmPhase === 'unknown'">
              <Button variant="ghost" type="button" :disabled="mutating" @click="startNewReviewNow">
                发起新的复核
              </Button>
              <Button type="button" :disabled="mutating" @click="replayReceipt">
                <LoaderCircle v-if="mutating" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
                查询重放
              </Button>
            </template>

            <template v-else-if="confirmPhase === 'rejected'">
              <Button variant="outline" type="button" :disabled="mutating" @click="startNewReviewNow">
                发起新的复核
              </Button>
            </template>

            <template v-else-if="confirmPhase === 'accepted'">
              <Button variant="ghost" type="button" :disabled="mutating" @click="startNewReviewNow">
                发起新的复核
              </Button>
              <Button type="button" @click="goToExecution">查看执行进度</Button>
            </template>

            <Button
              v-else-if="confirmPhase === 'idle'"
              type="button"
              :disabled="mutating"
              @click="confirmEnqueue"
            >
              确认入队
            </Button>
          </footer>
        </div>
      </DialogContent>
    </Dialog>
  </section>
</template>
