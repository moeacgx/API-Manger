<script setup lang="ts">
import { computed, onDeactivated, ref } from 'vue'
import { FlaskConical, Info, ListChecks, LoaderCircle, ShieldOff, TriangleAlert, X } from '@lucide/vue'
import type { fetchLines } from '@/api/catalog'
import type { ArtifactFile, PlanSpec, QualityApi, QualityJob } from '@/api/quality'
import { QualityApiError } from '@/api/quality'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { hasLiveJobs, useQuality } from '@/composables/useQuality'
import { describeQualityError, isQualityRetryable } from '@/lib/quality-error'
import { planEnabledCopy } from '@/lib/quality-format'
import CandidateDialog from './CandidateDialog.vue'
import EvidencePanel from './EvidencePanel.vue'
import ExecutionPanel from './ExecutionPanel.vue'
import PlanEditorDialog from './PlanEditorDialog.vue'
import PlanHeader from './PlanHeader.vue'
import PlanList from './PlanList.vue'

// 正式「模型测试」管理端。
// - 与 M1 模拟试测分开展示，名称、来源和证据都明确区分。
// - 默认先看证据与结果：测试类型、筛选、通过率/样本与运行记录。
// - 方案编辑、预算与手动执行保留在次级页签；授权、预算与候选仍由服务端判定。

const props = withDefaults(
  defineProps<{
    /** 仅测试注入；生产使用同源客户端。 */
    api?: QualityApi
    /** 仅测试注入目录检索。 */
    search?: typeof fetchLines
    autoLoad?: boolean
    /** 仅测试注入：替换浏览器保存动作。 */
    saveFile?: (file: ArtifactFile) => void
  }>(),
  // 布尔 prop 缺省会被 Vue 解析成 false；默认开启自动载入。
  { autoLoad: true },
)

const quality = useQuality({
  api: props.api,
  autoLoad: props.autoLoad,
  saveFile: props.saveFile,
})

const {
  plans,
  selectedKey,
  detail,
  currentOperation,
  currentAttempt,
  currentCancel,
  evidence,
  candidate,
  artifacts,
  saveConflict,
  notice,
  mutating,
  lineNames,
  loadPlans,
  loadMorePlans,
  selectPlan,
  savePlan,
  probeVersion,
  startExecution,
  replayExecution,
  startNewExecution,
  dismissAttempt,
  refreshSelectedPlan,
  refreshOperation,
  pausePolling,
  resumePolling,
  cancel,
  applyEvidenceFilters,
  clearEvidenceFilters,
  loadMoreEvidence,
  refreshEvidence,
  loadCandidate,
  closeCandidate,
  loadArtifacts,
  downloadArtifactFile,
  rememberLineNames,
  dismissNotice,
} = quality

const editorOpen = ref(false)
const editorMode = ref<'create' | 'edit'>('create')
/** 结果优先：首屏是证据与运行记录，方案管理与执行是显式次级页签。 */
const view = ref<'evidence' | 'plans'>('evidence')

const plan = computed(() => detail.value.plan)

const planTitle = computed(() => plan.value?.spec.name?.trim() || plan.value?.key || '')

const planEnabled = computed(() =>
  plan.value
    ? planEnabledCopy(plan.value.spec)
    : { text: '读取中', tone: 'neutral' as const, icon: LoaderCircle },
)

const executeBlocker = computed<'live' | 'unknown' | 'sending' | null>(() => {
  const attempt = currentAttempt.value
  if (attempt?.phase === 'sending') return 'sending'
  if (attempt?.phase === 'unknown') return 'unknown'
  const operation = currentOperation.value.operation
  if (operation && hasLiveJobs(operation)) return 'live'
  return null
})

/** 方案详情读取失败时，首屏也要说明是会话失效还是范围问题，而不是只显示空证据。 */
const planError = computed(() => {
  const state = detail.value
  if (state.phase !== 'error' || state.plan) return null
  const error = state.error
  const forbidden = error instanceof QualityApiError && error.kind === 'forbidden'
  return {
    title: forbidden ? '没有这个方案的范围权限' : describeQualityError(error).title,
    detail: describeQualityError(error).detail,
    forbidden,
    retryable: isQualityRetryable(error),
  }
})

/** 方案只保存线路 ID；名称来自本次检索、回执或证据里的请求模型。 */
const mergedNames = computed(() => {
  const names: Record<string, string> = { ...lineNames.value }
  for (const item of evidence.value.items) {
    const name = item.snapshot?.binding?.request_model
    if (name && !names[item.line_id]) names[item.line_id] = name
  }
  for (const job of currentOperation.value.operation?.items ?? []) {
    const name = job.snapshot?.binding.request_model
    if (name && !names[job.line_id]) names[job.line_id] = name
  }
  return names
})

const candidateLineName = computed(() => {
  const state = candidate.value
  if (!state.jobId) return null
  const job = currentOperation.value.operation?.items.find((item) => item.id === state.jobId)
  const lineId = state.result?.candidate?.line_id ?? job?.line_id
  if (!lineId) return null
  return mergedNames.value[lineId] ?? job?.snapshot?.binding.request_model ?? null
})

const noticeVariant = computed(() => {
  if (notice.value?.tone === 'error') return 'destructive' as const
  if (notice.value?.tone === 'warning') return 'warning' as const
  return 'default' as const
})

function openCreate() {
  editorMode.value = 'create'
  editorOpen.value = true
}

function openEdit() {
  if (!plan.value) return
  editorMode.value = 'edit'
  editorOpen.value = true
}

function openPlans() {
  view.value = 'plans'
}

async function submitPlan(payload: { key: string; expectedVersion: number; spec: PlanSpec }) {
  const result = await savePlan(payload.key, payload.expectedVersion, payload.spec)
  if (result.ok) editorOpen.value = false
}

async function togglePlan() {
  const current = plan.value
  if (!current) return
  // 启停也是新版本；冲突时只提示，不把编辑器带进冲突态。
  const result = await savePlan(current.key, current.version, {
    ...current.spec,
    enabled: !current.spec.enabled,
  })
  if (!result.ok) quality.clearSaveConflict()
}

function execute() {
  if (executeBlocker.value) return
  const current = plan.value
  if (!current) return
  void startExecution(current.key, current.version)
}

function onCancel(job: QualityJob) {
  void cancel(job)
}

function onCandidate(jobId: string) {
  void loadCandidate(jobId)
}

function onLinePicked(payload: { line_id: string; name: string }) {
  rememberLineNames({ [payload.line_id]: payload.name })
}

// KeepAlive 下离开页面只是停用：暂停浏览器轮询，避免后台继续读。
onDeactivated(() => {
  pausePolling()
})
</script>

<template>
  <section aria-labelledby="quality-title" class="space-y-5">
    <header class="flex flex-wrap items-start justify-between gap-4">
      <div class="min-w-0">
        <h2 id="quality-title" class="text-lg font-semibold">模型测试</h2>
        <p class="mt-1 max-w-3xl text-sm text-muted-foreground">
          按测试类型分开统计：只对已加载且适用的证据建页签；完成样本计入通过率，未测、证据不足与不适用单列，不跨类型合并。
        </p>
        <details class="mt-1 max-w-3xl">
          <summary class="cursor-pointer text-[11px] text-muted-foreground hover:text-foreground">
            执行边界
          </summary>
          <p class="mt-1 text-[11px] leading-5 text-muted-foreground">
            方案在独立质量队列运行真实测项；通过只成为「待确认候选」，不自动入库或同步。
            手动执行、计划预算与执行回执门禁在「方案与执行」页签里，授权与冲突仍由服务端判定。
          </p>
        </details>
      </div>
    </header>

    <Alert v-if="notice" :variant="noticeVariant">
      <Info class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
      <div class="flex w-full items-start justify-between gap-3">
        <AlertDescription>{{ notice.text }}</AlertDescription>
        <Button variant="ghost" size="sm" @click="dismissNotice">
          <X aria-hidden="true" />
          <span class="sr-only">关闭提示</span>
        </Button>
      </div>
    </Alert>

    <Tabs v-model="view" class="space-y-4">
      <TabsList aria-label="模型测试视图">
        <TabsTrigger value="evidence">
          <FlaskConical aria-hidden="true" />
          证据与结果
        </TabsTrigger>
        <TabsTrigger value="plans">
          <ListChecks aria-hidden="true" />
          方案与执行
        </TabsTrigger>
      </TabsList>

      <TabsContent value="evidence" class="mt-0 space-y-4">
        <!-- 当前方案只作证据范围说明；编辑、预算与执行留在次级页签。 -->
        <div
          v-if="plan"
          class="flex flex-wrap items-center justify-between gap-2 rounded-lg border bg-card px-3 py-2"
        >
          <div class="flex min-w-0 flex-wrap items-center gap-2">
            <span class="text-xs text-muted-foreground">当前方案</span>
            <span class="truncate text-sm font-medium">{{ planTitle }}</span>
            <span class="text-xs text-muted-foreground tabular-nums">v{{ plan.version }}</span>
            <Badge :variant="planEnabled.tone" class="px-2 py-0 text-xs">
              <component :is="planEnabled.icon" aria-hidden="true" />
              {{ planEnabled.text }}
            </Badge>
          </div>
          <Button variant="ghost" size="sm" @click="openPlans">管理方案</Button>
        </div>

        <Alert v-if="!plan && planError" variant="destructive">
          <component
            :is="planError.forbidden ? ShieldOff : TriangleAlert"
            class="mt-0.5 size-5 shrink-0 text-danger"
            aria-hidden="true"
          />
          <div class="grid gap-1">
            <AlertTitle>{{ planError.title }}</AlertTitle>
            <AlertDescription>
              {{ planError.detail }}
              <div v-if="planError.retryable" class="mt-2">
                <Button variant="outline" size="sm" @click="refreshSelectedPlan()">重试</Button>
              </div>
            </AlertDescription>
          </div>
        </Alert>

        <div
          v-else-if="!plan"
          class="rounded-lg border border-dashed bg-card p-6 text-center"
        >
          <template v-if="plans.phase === 'loading' || detail.phase === 'loading'">
            <LoaderCircle
              class="mx-auto size-5 animate-spin text-muted-foreground motion-reduce:animate-none"
              aria-hidden="true"
            />
            <p role="status" class="mt-2 text-sm text-muted-foreground">正在读取方案…</p>
          </template>
          <template v-else>
            <FlaskConical class="mx-auto size-6 text-muted-foreground" aria-hidden="true" />
            <p class="mt-2 font-medium">还没有可查看证据的正式方案</p>
            <p class="mx-auto mt-1 max-w-prose text-sm text-muted-foreground">
              证据按方案读取；先选择或新建一个正式方案，再回来查看测试类型、当前通过率与运行记录。
            </p>
            <Button variant="outline" class="mt-4" @click="openPlans">打开方案与执行</Button>
          </template>
        </div>

        <EvidencePanel
          v-else
          :state="evidence"
          :line-names="mergedNames"
          @apply="applyEvidenceFilters($event)"
          @clear="clearEvidenceFilters()"
          @load-more="loadMoreEvidence()"
          @refresh="refreshEvidence()"
        />
      </TabsContent>

      <TabsContent value="plans" class="mt-0 space-y-4">
        <p class="max-w-3xl text-sm text-muted-foreground">
          方案编辑、版本、计划预算与手动执行保留在这里；执行前仍会复核授权、预算与目标，回执未确认时按原操作键重放。
        </p>

        <div class="grid gap-8 md:grid-cols-[17rem_minmax(0,1fr)] md:items-start">
          <PlanList
            :state="plans"
            :selected-key="selectedKey"
            @select="selectPlan($event)"
            @create="openCreate"
            @retry="loadPlans(true)"
            @load-more="loadMorePlans()"
          />

          <div class="min-w-0 space-y-8">
            <PlanHeader
              :state="detail"
              :selected-key="selectedKey"
              :line-names="mergedNames"
              :busy="mutating"
              :execute-blocker="executeBlocker"
              @edit="openEdit"
              @toggle="togglePlan"
              @execute="execute"
              @refresh="refreshSelectedPlan()"
            />

            <ExecutionPanel
              v-if="plan"
              :plan="plan"
              :state="currentOperation"
              :attempt="currentAttempt"
              :busy="mutating"
              :cancel-busy-job-id="currentCancel.busyJobId"
              :line-names="mergedNames"
              :artifacts="artifacts"
              @execute="execute"
              @replay="replayExecution()"
              @new-execution="startNewExecution()"
              @refresh="refreshOperation()"
              @pause="pausePolling()"
              @resume="resumePolling()"
              @cancel="onCancel"
              @candidate="onCandidate"
              @load-artifacts="loadArtifacts($event)"
              @download-artifact="(jobId, item) => downloadArtifactFile(jobId, item)"
              @dismiss-attempt="dismissAttempt()"
            />
          </div>
        </div>
      </TabsContent>
    </Tabs>

    <PlanEditorDialog
      :open="editorOpen"
      :mode="editorMode"
      :plan="plan"
      :conflict="saveConflict"
      :saving="mutating"
      :search="search"
      @update:open="editorOpen = $event"
      @submit="submitPlan"
      @probe-version="probeVersion($event)"
      @line-picked="onLinePicked"
    />

    <CandidateDialog
      :state="candidate"
      :line-name="candidateLineName"
      @close="closeCandidate()"
      @retry="onCandidate"
    />
  </section>
</template>
