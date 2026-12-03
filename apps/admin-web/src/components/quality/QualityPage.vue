<script setup lang="ts">
import { computed, onDeactivated, ref } from 'vue'
import { FlaskConical, Info, X } from '@lucide/vue'
import type { fetchLines } from '@/api/catalog'
import type { ArtifactFile, PlanSpec, QualityApi, QualityJob } from '@/api/quality'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { hasLiveJobs, useQuality } from '@/composables/useQuality'
import CandidateDialog from './CandidateDialog.vue'
import EvidencePanel from './EvidencePanel.vue'
import ExecutionPanel from './ExecutionPanel.vue'
import PlanEditorDialog from './PlanEditorDialog.vue'
import PlanHeader from './PlanHeader.vue'
import PlanList from './PlanList.vue'

// 正式「模型测试」管理端。
// - 与 M1 模拟试测分开展示，名称、来源和证据都明确区分。
// - 只在浏览器里做只读展示与显式命令；授权、预算与候选都由服务端判定。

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

const plan = computed(() => detail.value.plan)

const executeBlocker = computed<'live' | 'unknown' | 'sending' | null>(() => {
  const attempt = currentAttempt.value
  if (attempt?.phase === 'sending') return 'sending'
  if (attempt?.phase === 'unknown') return 'unknown'
  const operation = currentOperation.value.operation
  if (operation && hasLiveJobs(operation)) return 'live'
  return null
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
  <div class="space-y-6">
    <div class="flex items-start gap-3 rounded-lg border bg-muted/40 p-4">
      <FlaskConical class="mt-0.5 size-5 shrink-0 text-muted-foreground" aria-hidden="true" />
      <div class="min-w-0 text-sm">
        <p class="font-medium">正式模型测试</p>
        <p class="mt-1 leading-relaxed text-muted-foreground">
          方案在独立质量队列上运行真实测项，预算按保守上界累计；通过也只会成为单线路的
          <strong class="font-medium text-foreground">待确认候选</strong>，不会自动入库或同步。
          它与「渠道入库」里的 M1 确定性模拟试测不是同一条链路。
        </p>
      </div>
    </div>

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

        <template v-if="plan">
          <ExecutionPanel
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

          <EvidencePanel
            :state="evidence"
            :line-names="mergedNames"
            @apply="applyEvidenceFilters($event)"
            @clear="clearEvidenceFilters()"
            @load-more="loadMoreEvidence()"
            @refresh="refreshEvidence()"
          />
        </template>
      </div>
    </div>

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
  </div>
</template>
