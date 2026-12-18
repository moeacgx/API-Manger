<script setup lang="ts">
import { computed, onDeactivated, ref } from 'vue'
import { ArrowLeft, Info, ListChecks, ShieldOff, TriangleAlert, X } from '@lucide/vue'
import type { fetchLines, LineItem } from '@/api/catalog'
import type { ArtifactFile, CheckKind, PlanDetail, PlanSpec, QualityApi, QualityJob } from '@/api/quality'
import type { ComparisonApi } from '@/api/quality-comparison'
import { isValidSiteId, QualityApiError } from '@/api/quality'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { HelpTip } from '@/components/ui/help'
import { hasLiveJobs, useQuality } from '@/composables/useQuality'
import { describeQualityError, isQualityRetryable } from '@/lib/quality-error'
import CandidateDialog from './CandidateDialog.vue'
import EvidencePanel from './EvidencePanel.vue'
import ExecutionPanel from './ExecutionPanel.vue'
import PlanEditorDialog from './PlanEditorDialog.vue'
import PlanHeader from './PlanHeader.vue'
import PlanList from './PlanList.vue'
import QuickTestPanel from './QuickTestPanel.vue'
import { QUALITY_TESTS, qualityTestFor } from '@/lib/quality-tests'

// 正式「模型测试」管理端。
// - 与 M1 模拟试测分开展示，名称、来源和证据都明确区分。
// - 默认先看证据与结果：标题短说明 → 测试类型 → 紧凑筛选 → 日柱图与通过率 → 运行列表。
// - 方案编辑、预算与手动执行是角落里的次要入口（独立视图），默认结果页不占整行导航或方案卡；
//   授权、预算与候选仍由服务端判定。

const props = withDefaults(
  defineProps<{
    /** 仅测试注入；生产使用同源客户端。 */
    api?: QualityApi
    /** 仅测试注入目录检索。 */
    search?: typeof fetchLines
    autoLoad?: boolean
    /** 仅测试注入：替换浏览器保存动作。 */
    saveFile?: (file: ArtifactFile) => void
    /** 仅测试注入：渠道质量对比读取与窗口时钟；生产使用同源客户端。 */
    comparisonApi?: ComparisonApi
    comparisonNow?: () => Date
    /** 当前会话用户 ID：只用于证据列表偏好分区，不参与任何请求。 */
    userId?: number | string | null
    /** 当前会话角色：只决定是否出现“编辑渠道”入口，授权仍由目录页与服务端裁决。 */
    role?: string | null
    /** Caller-supplied catalog identity; never a URL or credential. */
    initialTarget?: LineItem | null
    initialModelKey?: string | null
  }>(),
  // 布尔 prop 缺省会被 Vue 解析成 false；默认开启自动载入。
  { autoLoad: true },
)

/** 带归属的证据卡片跳转到渠道管理：只携带精确站点 ID 与意图，不带站点名。 */
interface OpenChannelPayload {
  siteId: string
  intent: 'groups' | 'edit'
}
const emit = defineEmits<{ 'open-channel': [payload: OpenChannelPayload] }>()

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
/** First-use controls are independent of plan/history availability. */
const view = ref<'evidence' | 'plans'>('evidence')
const testKind = ref<CheckKind>('availability')
const selectedChecks = ref<CheckKind[]>(['availability'])
const multiSelect = ref(false)
function toggleCheck(kind: CheckKind) {
  if (!multiSelect.value) {
    selectedChecks.value = [kind]
  } else if (selectedChecks.value.includes(kind)) {
    if (selectedChecks.value.length === 1) return
    selectedChecks.value = selectedChecks.value.filter(value => value !== kind)
  } else {
    selectedChecks.value = [...selectedChecks.value, kind]
  }
  testKind.value = selectedChecks.value.includes(kind) ? kind : selectedChecks.value[0]!
}
function toggleMultiple() {
  multiSelect.value = !multiSelect.value
  if (!multiSelect.value) selectedChecks.value = [testKind.value]
}
function reuseChecks(kinds: CheckKind[]) {
  selectedChecks.value = kinds
  multiSelect.value = kinds.length > 1
  testKind.value = kinds[0]!
}

function selectKind(kind: CheckKind) {
  testKind.value = qualityTestFor(kind).kind
  if (!multiSelect.value) selectedChecks.value = [testKind.value]
}
const quickBusy = ref(false)
const quickKey = ref<string | null>(null)
const reusePlan = ref<PlanDetail | null>(null)
const reuseNonce = ref(0)

function reuseSelectedPlan() {
  if (!plan.value) return
  reusePlan.value = plan.value
  reuseNonce.value++
  view.value = 'evidence'
}

const plan = computed(() => detail.value.plan)
const quickPlan = computed(() => plan.value?.key === quickKey.value ? plan.value : null)

function setQuickContext(key: string | null) {
  quickKey.value = key
  closeCandidate()
}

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

function openResults() {
  view.value = 'evidence'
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

/** 列表偏好分区键：缺失时为 null，面板自行回退到不持久化。 */
const preferenceOwner = computed(() =>
  props.userId === null || props.userId === undefined || props.userId === '' ? null : String(props.userId),
)
/** 只有精确 administrator 才显示编辑入口；这只是显隐，目录页与服务端再各自裁决。 */
const canEditChannel = computed(() => props.role === 'administrator')

/** 转发卡片的渠道直达请求；站点 ID 或意图不合规时丢弃，不改变当前方案、筛选或分页。 */
function onOpenChannel(payload: OpenChannelPayload) {
  if (!payload || !isValidSiteId(payload.siteId)) return
  if (payload.intent !== 'groups' && payload.intent !== 'edit') return
  emit('open-channel', { siteId: payload.siteId, intent: payload.intent })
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
  <section aria-label="模型测试" class="space-y-3">
    <header class="flex flex-wrap items-center gap-2">
      <p class="text-[11px] text-muted-foreground">通过只成为「待确认候选」，不自动入库或同步</p>
      <HelpTip label="统计口径与执行边界">
        <p>
          各测项独立统计。完成样本计入通过率，未测、证据不足与不适用单列。可用性详情可查看请求配置和样本记录。
        </p>
        <p class="mt-1.5">
          方案在独立质量队列运行真实测项；通过只成为「待确认候选」，不自动入库或同步。
          快速测试与管理方案共用正式执行链，授权、预算、版本及冲突仍由服务端判定。
        </p>
      </HelpTip>
      <Button
        v-if="view === 'evidence'"
        variant="ghost"
        size="sm"
        class="ml-auto"
        data-testid="plans-entry"
        :disabled="quickBusy"
        @click="openPlans"
      >
        <ListChecks aria-hidden="true" />
        管理方案
      </Button>
      <Button
        v-else
        variant="ghost"
        size="sm"
        class="ml-auto"
        data-testid="results-entry"
        @click="openResults"
      >
        <ArrowLeft aria-hidden="true" />
        返回结果
      </Button>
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

    <div v-if="view === 'evidence'" class="space-y-3">
      <div class="flex flex-wrap items-center justify-between gap-2">
        <h2 class="text-sm font-semibold">测试项目 · 已选 {{ selectedChecks.length }} 项</h2>
        <Button type="button" variant="outline" size="sm" :aria-pressed="multiSelect" :disabled="quickBusy" @click="toggleMultiple">{{ multiSelect ? '切换单选' : '多选测项' }}</Button>
      </div>
      <div class="grid grid-cols-4 gap-1.5 lg:grid-cols-7" role="group" aria-label="选择测试项目">
        <Button v-for="item in QUALITY_TESTS" :key="item.kind" :variant="selectedChecks.includes(item.kind) ? 'default' : 'outline'" class="h-auto min-h-10 whitespace-normal px-1.5 py-2 text-xs" :aria-pressed="selectedChecks.includes(item.kind)" :disabled="quickBusy" @click="toggleCheck(item.kind)">{{ item.label }}</Button>
      </div>
      <QuickTestPanel
        :quality="quality" :api="api" :kind="selectedChecks[0]!" :selected-kinds="selectedChecks" @update:kind="selectKind" @update:kinds="reuseChecks"
        :initial-target="initialTarget" :initial-model-key="initialModelKey"
        :reuse-plan="reusePlan" :reuse-nonce="reuseNonce"
        @busy="quickBusy = $event" @execution-context="setQuickContext"
      />
      <section aria-label="本次测试结果" class="min-w-0 rounded-lg border bg-card p-3">
        <h2 class="text-sm font-semibold">本次测试结果</h2>
        <ExecutionPanel
          v-if="quickPlan"
          :key="quickPlan.key" :plan="quickPlan" :state="currentOperation" :attempt="currentAttempt"
          :busy="mutating || quickBusy" :cancel-busy-job-id="currentCancel.busyJobId"
          :line-names="mergedNames" :artifacts="artifacts"
          @execute="execute" @replay="replayExecution()" @new-execution="startNewExecution()"
          @refresh="refreshOperation()" @pause="pausePolling()" @resume="resumePolling()"
          @cancel="onCancel" @candidate="onCandidate" @load-artifacts="loadArtifacts($event)"
          @download-artifact="(jobId, item) => downloadArtifactFile(jobId, item)" @dismiss-attempt="dismissAttempt()"
        />
        <p v-else class="mt-1 text-sm text-muted-foreground">选择对象和测项后开始测试。</p>
      </section>
      <div class="flex flex-wrap items-end justify-between gap-2">
        <h2 class="text-sm font-semibold">测试记录与渠道对比</h2>
        <label class="grid min-w-0 gap-1 text-xs text-muted-foreground">历史所属方案
          <select class="h-9 max-w-full rounded-md border bg-card px-2 text-sm" :value="selectedKey ?? ''" :disabled="quickBusy" @change="selectPlan(($event.target as HTMLSelectElement).value)">
            <option value="" disabled>暂无可读方案</option>
            <option v-for="row in plans.rows" :key="row.key" :value="row.key">{{ row.detail?.spec.name ?? row.key }}</option>
          </select>
        </label>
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

      <p v-else-if="!plan" role="status" class="rounded-lg border border-dashed p-3 text-sm text-muted-foreground">
        {{ plans.phase === 'loading' || detail.phase === 'loading' ? '正在读取历史方案…' : plans.phase === 'error' ? '历史方案读取失败，请重试。上方测试入口仍可使用。' : '尚无方案历史。可在上方选择对象并开始测试，无需先命名长期方案。' }}
        <Button v-if="plans.phase === 'error'" variant="ghost" size="sm" @click="loadPlans(true)">重试读取</Button>
      </p>

      <EvidencePanel
        v-else
        :state="evidence"
        :active-kind="testKind"
        @update:active-kind="selectKind"
        :line-names="mergedNames"
        :preference-owner="preferenceOwner"
        :can-edit-channel="canEditChannel"
        :plan-version="plan.version"
        :comparison-api="comparisonApi"
        :comparison-now="comparisonNow"
        @open-channel="onOpenChannel($event)"
        @apply="applyEvidenceFilters($event)"
        @clear="clearEvidenceFilters()"
        @load-more="loadMoreEvidence()"
        @refresh="refreshEvidence()"
      />
    </div>

    <div v-else class="space-y-4">
      <div class="flex flex-wrap items-center gap-2">
        <p class="text-[11px] text-muted-foreground">执行前仍会复核授权、预算与目标</p>
        <HelpTip label="方案与执行口径">
          方案编辑、版本、计划预算与手动执行保留在这里；执行前仍会复核授权、预算与目标，回执未确认时按原操作键重放。
        </HelpTip>
      </div>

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
          <Button v-if="plan" variant="outline" @click="reuseSelectedPlan">复用对象与测项到快速测试</Button>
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
  </section>
</template>
