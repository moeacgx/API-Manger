<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import { ArrowLeft, ArrowRight, Info, TriangleAlert, X } from '@lucide/vue'
import type { fetchLines, LineItem } from '@/api/catalog'
import type { PlanDetail, PlanSpec } from '@/api/quality'
import { fetchPlanDefaults } from '@/api/quality'
import type { SaveConflict } from '@/composables/useQuality'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import {
  buildSpec,
  draftFromSpec,
  emptyDraft,
  errorFor,
  selectionFromLine,
  type CheckDraft,
  type CheckMode,
  type DraftError,
  type PlanDraft,
  type SelectionDraft,
} from '@/lib/quality-draft'
import { planKeyError } from '@/lib/quality-format'
import CatalogLineSearch from './CatalogLineSearch.vue'
import NumberField from './NumberField.vue'
import PlanCheckItem from './PlanCheckItem.vue'
import PlanReviewSummary from './PlanReviewSummary.vue'
import PlanWizardProgress from './PlanWizardProgress.vue'

// 方案编辑器：单窗口分步向导。
// - 主线：名称 → 稳定键（新建）→ 测试对象 → 测项 → 是否启用 → 复核保存。
// - 执行参数、预算与缓存是复核页的进阶入口，默认沿用草稿值，返回复核不丢改动。
// - 只有复核页显式保存；前进、返回、进入进阶说明都不提交，也不自动启用。
// - 新建发送 expected_version=0；编辑沿用“打开时实际读取”的版本。
// - 409 不覆盖服务端：草稿留在表单里，显式读取服务端版本后才允许按新版本重提。

type StepId =
  | 'name'
  | 'key'
  | 'objects'
  | 'checks'
  | 'enabled'
  | 'execution'
  | 'budget'
  | 'review'

type ReviewEditStep =
  | 'name'
  | 'key'
  | 'objects'
  | 'checks'
  | 'enabled'
  | 'execution'
  | 'budget'

interface WizardStep {
  id: StepId
  label: string
}

const props = defineProps<{
  open: boolean
  mode: 'create' | 'edit'
  plan: PlanDetail | null
  conflict: SaveConflict | null
  saving: boolean
  search?: typeof fetchLines
}>()

const emit = defineEmits<{
  'update:open': [open: boolean]
  submit: [{ key: string; expectedVersion: number; spec: PlanSpec }]
  'probe-version': [key: string]
  'line-picked': [{ line_id: string; name: string }]
}>()

const MAIN_STEPS_CREATE: readonly WizardStep[] = [
  { id: 'name', label: '名称' },
  { id: 'key', label: '稳定键' },
  { id: 'objects', label: '测试对象' },
  { id: 'checks', label: '测项' },
  { id: 'enabled', label: '启用' },
  { id: 'review', label: '复核' },
]

const MAIN_STEPS_EDIT: readonly WizardStep[] = [
  { id: 'name', label: '名称' },
  { id: 'objects', label: '测试对象' },
  { id: 'checks', label: '测项' },
  { id: 'enabled', label: '启用' },
  { id: 'review', label: '复核' },
]

const STEP_LABELS: Record<StepId, string> = {
  name: '名称',
  key: '稳定键',
  objects: '测试对象',
  checks: '测项',
  enabled: '启用',
  execution: '执行参数',
  budget: '预算与缓存',
  review: '复核',
}

const STEP_COPY: Record<Exclude<StepId, 'review'>, { title: string; lead: string }> = {
  name: {
    title: '方案名称',
    lead: '先给方案一个能认出来的名字。它只用于列表、证据和通知；保存后还能改名，改名会生成新版本。',
  },
  key: {
    title: '稳定键',
    lead: '稳定键是方案的服务端身份，预算也按它累计；保存后不能修改。',
  },
  objects: {
    title: '测试对象',
    lead: '从目录里挑要测试的模型线路。每条线路代表某个站点分组里的一个模型；下一步再单独给它选测项。',
  },
  checks: {
    title: '测项',
    lead: '一次只配置当前对象。每条线路至少要有一个必测项；未使用的测项不会提交。默认已按常见组合填好，样本数需要时再展开。',
  },
  enabled: {
    title: '保存后启用',
    lead: '新方案默认保持停用。停用方案可以保存和读取，但不会产生可执行任务；启用要在这里显式选择，并作为新版本提交。',
  },
  execution: {
    title: '执行参数',
    lead: '控制发送节奏、观察窗和超时。默认值来自当前草稿；只改这一页的字段，不会重设其他步骤。',
  },
  budget: {
    title: '预算与缓存',
    lead: '预算按保守预留累计，超出会被计划预算拦住；缓存策略只影响缓存稳定性测项的判定。默认值来自当前草稿。',
  },
}

const draft = ref<PlanDraft>(emptyDraft())
const draftKey = ref('')
const baseVersion = ref(0)
const step = ref<StepId>('name')
const history = ref<StepId[]>([])
const visited = ref<StepId[]>(['name'])
const currentSelectionIndex = ref(0)
const errors = ref<DraftError[]>([])
const errorBox = ref<HTMLElement | null>(null)
const stepBody = ref<HTMLElement | null>(null)
const scroller = ref<HTMLElement | null>(null)
const defaultsHint = ref('')

watch(
  () => props.open,
  (open, _old, onCleanup) => {
    defaultsHint.value = ''
    if (!open) {
      errors.value = []
      return
    }
    initialize()
    if (props.mode !== 'create') return
    const controller = new AbortController()
    onCleanup(() => controller.abort())
    const initial = draft.value
    defaultsHint.value = '正在读取全局试测默认值…'
    void fetchPlanDefaults(controller.signal).then(value => {
      if (controller.signal.aborted || draft.value !== initial) return
      if (step.value !== 'name' || visited.value.length !== 1) {
        defaultsHint.value = '已开始编辑，请在执行步骤核对当前参数。'
        return
      }
      initial.rounds = String(value.rounds)
      initial.interval_seconds = String(value.interval_seconds)
      initial.minimum_observation_seconds = String(value.minimum_observation_seconds)
      defaultsHint.value = ''
    }).catch(() => {
      if (!controller.signal.aborted) defaultsHint.value = '未能读取全局默认值，请在执行步骤手动核对参数。'
    })
  },
  { immediate: true },
)

function initialize() {
  if (props.mode === 'edit' && props.plan) {
    draft.value = draftFromSpec(props.plan.spec)
    draftKey.value = props.plan.key
    baseVersion.value = props.plan.version
  } else {
    draft.value = emptyDraft()
    draftKey.value = ''
    baseVersion.value = 0
  }
  step.value = 'name'
  history.value = []
  visited.value = ['name']
  currentSelectionIndex.value = 0
  errors.value = []
}

const mainSteps = computed<readonly WizardStep[]>(() =>
  props.mode === 'create' ? MAIN_STEPS_CREATE : MAIN_STEPS_EDIT,
)

const title = computed(() =>
  props.mode === 'edit' ? `编辑方案 v${baseVersion.value}` : '新建正式方案',
)

const stepCopy = computed(() => {
  if (step.value === 'review') {
    return {
      title: '核对并保存',
      lead:
        props.mode === 'edit'
          ? `保存只发生在这个页面，不会自动提交或启用。服务端当前 v${baseVersion.value}；保存会创建 v${baseVersion.value + 1}，旧排队会废止，预算继续累计在稳定键上。`
          : '保存只发生在这个页面，不会自动提交或启用。新建以 expected_version=0 提交；保存后按上一步的选择保持停用或启用。',
    }
  }
  return STEP_COPY[step.value]
})

const advancedLabel = computed(() =>
  step.value === 'execution' ? '执行参数' : step.value === 'budget' ? '预算与缓存' : null,
)

const progressCurrent = computed(() => (advancedLabel.value ? 'review' : step.value))
const isAdvanced = computed(() => advancedLabel.value !== null)
const reviewVisited = computed(() => visited.value.includes('review'))

const preview = computed(() => buildSpec(draft.value))
const previewErrors = computed(() => (preview.value.ok ? [] : preview.value.errors))
const previewWarnings = computed(() => preview.value.warnings)

/** 复核页以当前草稿的完整校验为准；其他步骤只显示本步验证失败留下的错误。 */
const displayedErrors = computed<DraftError[]>(() => {
  if (step.value === 'review') return previewErrors.value
  return errors.value.filter((error) => stepOf(error.field) === step.value)
})

const keyIssue = computed(() => (props.mode === 'create' ? planKeyError(draftKey.value) : null))

/** 冲突只对“同一个键”的草稿有意义；改名后不再套用旧冲突。 */
const keyTaken = computed(
  () =>
    props.mode === 'create' &&
    props.conflict !== null &&
    props.conflict.key === draftKey.value &&
    props.conflict.attemptedVersion === 0,
)

const versionConflict = computed(
  () =>
    props.mode === 'edit' &&
    props.conflict !== null &&
    props.plan !== null &&
    props.conflict.key === props.plan.key &&
    props.conflict.attemptedVersion > 0,
)

const needsProbe = computed(
  () => versionConflict.value && props.conflict?.serverVersion == null,
)

const canSubmit = computed(() => !props.saving && !needsProbe.value && !keyTaken.value)

const selectedIds = computed(() => draft.value.selections.map((selection) => selection.line_id))

const currentSelection = computed<SelectionDraft | null>(
  () => draft.value.selections[currentSelectionIndex.value] ?? null,
)

watch(
  () => draft.value.selections.length,
  (length) => {
    if (currentSelectionIndex.value > length - 1) {
      currentSelectionIndex.value = Math.max(0, length - 1)
    }
  },
)

function stepOf(field: string): StepId {
  if (field === 'name') return 'name'
  if (field === 'key') return 'key'
  if (field === 'selections') return 'objects'
  if (field.startsWith('selection.')) {
    const rest = field.slice('selection.'.length)
    return rest.includes('.') ? 'checks' : 'objects'
  }
  if (
    field.startsWith('line_budget') ||
    field.startsWith('plan_budget') ||
    field.startsWith('cache_')
  ) {
    return 'budget'
  }
  return 'execution'
}

function lineIdFrom(field: string): string | null {
  if (!field.startsWith('selection.')) return null
  const rest = field.slice('selection.'.length)
  const dot = rest.indexOf('.')
  return dot === -1 ? rest : rest.slice(0, dot)
}

function addLine(line: LineItem) {
  if (draft.value.selections.some((selection) => selection.line_id === line.id)) return
  if (draft.value.selections.length >= 32) {
    errors.value = [{ field: 'selections', message: '最多 32 条线路' }]
    focusErrors()
    return
  }
  draft.value.selections.push(selectionFromLine(line))
  currentSelectionIndex.value = draft.value.selections.length - 1
  errors.value = []
  emit('line-picked', { line_id: line.id, name: line.model_name })
}

function removeLine(index: number) {
  draft.value.selections.splice(index, 1)
  if (currentSelectionIndex.value > draft.value.selections.length - 1) {
    currentSelectionIndex.value = Math.max(0, draft.value.selections.length - 1)
  }
  errors.value = []
}

function setCheckMode(check: CheckDraft, mode: CheckMode) {
  check.mode = mode
}

function onCheckSamples(check: CheckDraft, value: string) {
  check.samples = value
}

function onCheckMinimum(check: CheckDraft, value: string) {
  check.minimum_samples = value
}

function selectionError(selection: SelectionDraft): string | null {
  return (
    errorFor(displayedErrors.value, `selection.${selection.line_id}`) ??
    errorFor(displayedErrors.value, `selection.${selection.line_id}.checks`)
  )
}

function checkFieldError(
  selection: SelectionDraft,
  check: CheckDraft,
  field: 'samples' | 'minimum_samples',
): string | null {
  return errorFor(displayedErrors.value, `selection.${selection.line_id}.${check.kind}.${field}`)
}

function focusErrors() {
  void nextTick(() => {
    errorBox.value?.scrollIntoView?.({ block: 'nearest' })
    errorBox.value?.focus?.()
  })
}

function focusFirstErrorSelection(list: DraftError[]) {
  const lineId = list.map((error) => lineIdFrom(error.field)).find((id) => id !== null)
  if (!lineId) return
  const index = draft.value.selections.findIndex((selection) => selection.line_id === lineId)
  if (index >= 0) currentSelectionIndex.value = index
}

function validateStep(id: StepId): boolean {
  const list: DraftError[] =
    id === 'key'
      ? keyIssue.value
        ? [{ field: 'key', message: keyIssue.value }]
        : []
      : previewErrors.value.filter((error) => stepOf(error.field) === id)
  if (list.length > 0) {
    errors.value = list
    if (id === 'checks') focusFirstErrorSelection(list)
    focusErrors()
    return false
  }
  errors.value = []
  return true
}

function setStep(next: StepId) {
  step.value = next
  if (!visited.value.includes(next)) visited.value.push(next)
  void nextTick(() => {
    stepBody.value?.focus?.({ preventScroll: true })
    scroller.value?.scrollTo?.({ top: 0 })
  })
}

function go(next: StepId) {
  if (next === step.value) return
  // 从复核页回到某一步时带上完整校验结果，目标步骤才能在内联位置指出同一个问题；
  // 其余情况不沿用旧错误，避免已改好的字段还挂着过期提示。
  errors.value = step.value === 'review' ? previewErrors.value : []
  history.value.push(step.value)
  setStep(next)
}

function back() {
  const previous = history.value.pop()
  if (previous) setStep(previous)
}

function returnToReview() {
  if (step.value === 'review') return
  if (history.value.at(-1) === 'review') history.value.pop()
  setStep('review')
}

function onProgressSelect(id: string) {
  if (!mainSteps.value.some((entry) => entry.id === id)) return
  go(id as StepId)
}

function next() {
  if (props.saving) return
  if (step.value === 'review') return
  if (step.value === 'execution' || step.value === 'budget') {
    if (validateStep(step.value)) go('review')
    return
  }
  if (!validateStep(step.value)) return
  const index = mainSteps.value.findIndex((entry) => entry.id === step.value)
  const following = mainSteps.value[index + 1]
  if (following) go(following.id)
}

function onReviewEdit(editStep: ReviewEditStep, lineId?: string) {
  if (editStep === 'checks' && lineId) {
    const index = draft.value.selections.findIndex((selection) => selection.line_id === lineId)
    if (index >= 0) currentSelectionIndex.value = index
  }
  go(editStep as StepId)
}

interface ErrorGroup {
  step: StepId
  label: string
  messages: string[]
  lineId: string | null
}

const errorGroups = computed<ErrorGroup[]>(() => {
  const groups = new Map<StepId, ErrorGroup>()
  for (const error of displayedErrors.value) {
    const target = stepOf(error.field)
    const lineId = target === 'checks' ? lineIdFrom(error.field) : null
    const existing = groups.get(target)
    if (existing) {
      existing.messages.push(error.message)
      if (!existing.lineId) existing.lineId = lineId
    } else {
      groups.set(target, {
        step: target,
        label: STEP_LABELS[target],
        messages: [error.message],
        lineId,
      })
    }
  }
  return [...groups.values()]
})

function fixGroup(group: ErrorGroup) {
  if (group.lineId) {
    const index = draft.value.selections.findIndex(
      (selection) => selection.line_id === group.lineId,
    )
    if (index >= 0) currentSelectionIndex.value = index
  }
  go(group.step)
}

function submit() {
  if (!canSubmit.value) return
  if (props.mode === 'create' && keyIssue.value) {
    errors.value = [{ field: 'key', message: keyIssue.value }]
    go('key')
    return
  }
  const result = preview.value
  if (!result.ok) {
    errors.value = result.errors
    focusErrors()
    return
  }
  errors.value = []
  const key = props.mode === 'create' ? draftKey.value : (props.plan?.key ?? '')
  const expected =
    props.mode === 'create'
      ? 0
      : versionConflict.value && props.conflict?.serverVersion != null
        ? props.conflict.serverVersion
        : baseVersion.value
  emit('submit', { key, expectedVersion: expected, spec: result.spec })
}

/** 回车只在当前步骤前进；只有复核页的提交按钮会保存。 */
function onFormSubmit(event: Event) {
  if (event.target !== event.currentTarget) return
  event.preventDefault()
  if (step.value === 'review') submit()
  else next()
}

function onOpenChange(open: boolean) {
  emit('update:open', open)
}
</script>

<template>
  <Dialog :open="open" @update:open="onOpenChange">
    <DialogContent>
      <header class="flex shrink-0 items-start justify-between gap-4 border-b p-4">
        <div class="min-w-0">
          <DialogTitle>{{ title }}</DialogTitle>
          <DialogDescription class="mt-1">
            <template v-if="mode === 'create'">
              按步骤填写；最后一页才保存。新建以 expected_version=0 提交，保存后先保持停用，启用也是显式的新版本。
            </template>
            <template v-else>
              按步骤核对；最后一页才保存。保存会创建新版本并废止旧排队，预算继续累计在稳定键上。
            </template>
          </DialogDescription>
        </div>
        <DialogClose as-child>
          <Button variant="ghost" size="sm" :disabled="saving">
            <X aria-hidden="true" />
            <span class="sr-only">关闭方案编辑器</span>
          </Button>
        </DialogClose>
      </header>

      <PlanWizardProgress
        :steps="mainSteps"
        :current="progressCurrent"
        :visited="visited"
        :advanced="advancedLabel"
        @select="onProgressSelect"
      />
      <p v-if="defaultsHint" role="status" class="px-4 text-xs text-muted-foreground">{{ defaultsHint }}</p>

      <form
        class="flex min-h-0 flex-1 flex-col"
        data-testid="plan-wizard-form"
        @submit="onFormSubmit"
      >
        <div ref="scroller" class="min-h-0 flex-1 overflow-y-auto">
          <div class="space-y-4 p-4">
            <div ref="stepBody" tabindex="-1" class="space-y-4 outline-none">
              <div class="flex flex-wrap items-start justify-between gap-2">
                <div class="min-w-0">
                  <h2 class="text-base font-semibold">{{ stepCopy.title }}</h2>
                  <p class="mt-1 max-w-prose text-sm text-muted-foreground">
                    {{ stepCopy.lead }}
                  </p>
                </div>
                <Button
                  v-if="reviewVisited && step !== 'review' && !isAdvanced"
                  type="button"
                  variant="ghost"
                  size="sm"
                  @click="go('review')"
                >
                  回到复核
                </Button>
              </div>

              <section v-if="step === 'name'" class="grid max-w-xl gap-1.5">
                <Label for="quality-plan-name">方案名称</Label>
                <Input
                  id="quality-plan-name"
                  v-model="draft.name"
                  autocomplete="off"
                  aria-describedby="quality-plan-name-hint"
                  :aria-invalid="errorFor(displayedErrors, 'name') ? 'true' : undefined"
                />
                <p id="quality-plan-name-hint" class="text-xs text-muted-foreground">
                  最多 200 字节（约 66 个汉字），不能包含换行或控制字符。
                </p>
                <p v-if="errorFor(displayedErrors, 'name')" class="text-xs text-danger">
                  {{ errorFor(displayedErrors, 'name') }}
                </p>
              </section>

              <section v-else-if="step === 'key'" class="grid max-w-xl gap-1.5">
                <Label for="quality-plan-key">稳定键</Label>
                <Input
                  id="quality-plan-key"
                  v-model="draftKey"
                  autocomplete="off"
                  placeholder="例如 text_availability_candy"
                  aria-describedby="quality-plan-key-hint"
                  :aria-invalid="keyIssue || keyTaken ? 'true' : undefined"
                />
                <p id="quality-plan-key-hint" class="text-xs text-muted-foreground">
                  小写字母开头，只能包含小写字母、数字和下划线，最多 64 个字符；保存后不可更改。
                </p>
                <p class="text-xs text-muted-foreground">
                  预算按稳定键累计，改版不会清零。
                </p>
                <p v-if="draftKey && keyIssue" class="text-xs text-danger">{{ keyIssue }}</p>
                <p v-else-if="keyTaken" class="text-xs text-danger">
                  这个稳定键在服务端已经存在；请换一个，或关闭编辑器后从列表打开已有方案。
                </p>
              </section>

              <section v-else-if="step === 'objects'" class="space-y-3">
                <div class="flex flex-wrap items-baseline justify-between gap-2">
                  <h3 class="text-sm font-semibold">从目录加入线路</h3>
                  <span class="text-xs text-muted-foreground tabular-nums">
                    已选 {{ draft.selections.length }} / 32 条
                  </span>
                </div>
                <p class="text-xs text-muted-foreground">
                  至少 1 条、最多 32 条。线路身份只用服务端的
                  <span class="font-mono">line_id</span> 与
                  <span class="font-mono">group_id</span>，名称只用于显示。
                </p>

                <CatalogLineSearch :search="search" :selected="selectedIds" @pick="addLine" />

                <p v-if="errorFor(displayedErrors, 'selections')" class="text-xs text-danger">
                  {{ errorFor(displayedErrors, 'selections') }}
                </p>

                <ul v-if="draft.selections.length > 0" class="space-y-2">
                  <li
                    v-for="(selection, index) in draft.selections"
                    :key="selection.line_id"
                    class="rounded-lg border bg-card p-3"
                  >
                    <div class="flex flex-wrap items-start justify-between gap-2">
                      <div class="min-w-0">
                        <p class="truncate text-sm font-medium">
                          {{ selection.model_name || selection.line_id }}
                        </p>
                        <p class="font-mono text-xs break-all text-muted-foreground">
                          {{ selection.line_id }}
                        </p>
                        <p class="text-xs text-muted-foreground">
                          {{ selection.site_name || '未命名站点' }} /
                          {{ selection.group_name || '未命名分组' }} · 分组
                          <span class="font-mono">{{ selection.group_id }}</span>
                        </p>
                        <p v-if="!selection.listed" class="text-xs text-warning">
                          目录未上架；执行前服务端会重新核对目录与授权。
                        </p>
                      </div>
                      <Button
                        type="button"
                        variant="ghost"
                        size="sm"
                        :aria-label="`移除 ${selection.model_name || selection.line_id}`"
                        @click="removeLine(index)"
                      >
                        <X aria-hidden="true" />
                        移除
                      </Button>
                    </div>
                  </li>
                </ul>
                <p v-else class="rounded-md border border-dashed p-3 text-sm text-muted-foreground">
                  还没有测试对象；先检索并加入一条线路，再点“下一步”。
                </p>
              </section>

              <section v-else-if="step === 'checks'" class="space-y-3">
                <div v-if="!currentSelection" class="rounded-md border border-dashed p-3 text-sm">
                  <p>还没有测试对象；先回到上一步从目录加入线路。</p>
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    class="mt-2"
                    @click="go('objects')"
                  >
                    回到测试对象
                  </Button>
                </div>

                <template v-else>
                  <div class="flex flex-wrap items-center justify-between gap-2">
                    <p class="text-xs text-muted-foreground tabular-nums">
                      当前对象 {{ currentSelectionIndex + 1 }} /
                      {{ draft.selections.length }}
                    </p>
                    <p class="text-xs text-muted-foreground">
                      每条线路至少一个必测项；切换对象不会丢掉已填的测项。
                    </p>
                  </div>

                  <div class="flex flex-wrap gap-1.5" role="group" aria-label="切换当前测试对象">
                    <button
                      v-for="(selection, index) in draft.selections"
                      :key="selection.line_id"
                      type="button"
                      class="inline-flex min-h-9 items-center rounded-md border px-2.5 text-xs font-medium transition-colors"
                      :class="
                        index === currentSelectionIndex
                          ? 'border-primary bg-primary text-primary-foreground'
                          : 'bg-card text-foreground hover:bg-accent hover:text-accent-foreground'
                      "
                      :aria-pressed="index === currentSelectionIndex ? 'true' : 'false'"
                      @click="currentSelectionIndex = index"
                    >
                      {{ selection.model_name || selection.line_id }}
                    </button>
                  </div>

                  <div class="rounded-lg border bg-card">
                    <div class="border-b p-3">
                      <p class="truncate text-sm font-medium">
                        {{ currentSelection.model_name || currentSelection.line_id }}
                      </p>
                      <p class="font-mono text-xs break-all text-muted-foreground">
                        {{ currentSelection.line_id }}
                      </p>
                      <p class="text-xs text-muted-foreground">
                        {{ currentSelection.site_name || '未命名站点' }} /
                        {{ currentSelection.group_name || '未命名分组' }} · 分组
                        <span class="font-mono">{{ currentSelection.group_id }}</span>
                      </p>
                      <p v-if="!currentSelection.listed" class="text-xs text-warning">
                        目录未上架；执行前服务端会重新核对目录与授权。
                      </p>
                    </div>

                    <p
                      v-if="selectionError(currentSelection)"
                      class="border-b bg-danger-soft px-3 py-2 text-xs text-danger"
                    >
                      {{ selectionError(currentSelection) }}
                    </p>

                    <div class="divide-y px-3">
                      <PlanCheckItem
                        v-for="check in currentSelection.checks"
                        :key="check.kind"
                        :check="check"
                        :samples-error="checkFieldError(currentSelection, check, 'samples')"
                        :minimum-error="
                          checkFieldError(currentSelection, check, 'minimum_samples')
                        "
                        @update:mode="setCheckMode(check, $event)"
                        @update:samples="onCheckSamples(check, $event)"
                        @update:minimum="onCheckMinimum(check, $event)"
                      />
                    </div>
                  </div>
                </template>
              </section>

              <section v-else-if="step === 'enabled'" class="max-w-xl space-y-3">
                <label class="flex items-start gap-2 rounded-lg border bg-card p-3">
                  <Checkbox id="quality-plan-enabled" v-model="draft.enabled" class="mt-0.5" />
                  <span>
                    <Label for="quality-plan-enabled">保存后启用</Label>
                    <span class="block text-xs text-muted-foreground">
                      停用的方案可以保存和读取，但不会产生可执行任务。启用会作为新版本提交。
                    </span>
                  </span>
                </label>
                <p class="text-xs text-muted-foreground">
                  默认不勾选；这里不会自动启用，服务端仍会核对权限与受信登记。
                </p>
              </section>

              <section v-else-if="step === 'execution'" class="space-y-4">
                <p class="text-xs text-muted-foreground">
                  范围写在各字段下方；留空或越界会在“下一步”时指出具体字段。
                </p>

                <fieldset class="space-y-3">
                  <legend class="text-sm font-semibold">节奏</legend>
                  <div class="grid gap-3 sm:grid-cols-2">
                    <NumberField
                      id="quality-rounds"
                      v-model="draft.rounds"
                      label="轮次（1–20）"
                      hint="一次执行最多跑几轮"
                      :error="errorFor(displayedErrors, 'rounds')"
                    />
                    <NumberField
                      id="quality-interval"
                      v-model="draft.interval_seconds"
                      label="轮间隔（秒）"
                      hint="1–86,400；轮与轮之间等待多久"
                      :error="errorFor(displayedErrors, 'interval_seconds')"
                    />
                    <NumberField
                      id="quality-periodic"
                      v-model="draft.periodic_seconds"
                      label="周期（秒）"
                      hint="60–604,800；留空表示仅手动"
                      :error="errorFor(displayedErrors, 'periodic_seconds')"
                    />
                  </div>
                </fieldset>

                <fieldset class="space-y-3">
                  <legend class="text-sm font-semibold">观察与时限</legend>
                  <div class="grid gap-3 sm:grid-cols-2">
                    <NumberField
                      id="quality-observation"
                      v-model="draft.minimum_observation_seconds"
                      label="最小观察窗（秒）"
                      hint="0–604,800；整轮时长至少要覆盖这么久"
                      :error="errorFor(displayedErrors, 'minimum_observation_seconds')"
                    />
                    <NumberField
                      id="quality-sample-ms"
                      v-model="draft.sample_observation_ms"
                      label="样本观察时长（毫秒）"
                      hint="不能超过整轮时限"
                      :error="errorFor(displayedErrors, 'sample_observation_ms')"
                    />
                    <NumberField
                      id="quality-round-timeout"
                      v-model="draft.round_timeout_seconds"
                      label="整轮时限（秒）"
                      hint="1–55"
                      :error="errorFor(displayedErrors, 'round_timeout_seconds')"
                    />
                    <NumberField
                      id="quality-request-timeout"
                      v-model="draft.request_timeout_seconds"
                      label="单请求时限（秒）"
                      hint="1–10"
                      :error="errorFor(displayedErrors, 'request_timeout_seconds')"
                    />
                  </div>
                </fieldset>

                <fieldset class="space-y-3">
                  <legend class="text-sm font-semibold">并发与请求</legend>
                  <div class="grid gap-3 sm:grid-cols-2">
                    <NumberField
                      id="quality-concurrency"
                      v-model="draft.maximum_concurrency"
                      label="计划并发"
                      hint="1–8；同时最多跑几条线路"
                      :error="errorFor(displayedErrors, 'maximum_concurrency')"
                    />
                    <NumberField
                      id="quality-round-requests"
                      v-model="draft.round_requests"
                      label="每轮请求数"
                      hint="1–128"
                      :error="errorFor(displayedErrors, 'round_requests')"
                    />
                  </div>
                </fieldset>
              </section>

              <section v-else-if="step === 'budget'" class="space-y-4">
                <fieldset class="space-y-3">
                  <legend class="text-sm font-semibold">每线预算</legend>
                  <div class="grid gap-3 sm:grid-cols-3">
                    <NumberField
                      id="quality-line-requests"
                      v-model="draft.line_budget.requests"
                      label="每线请求上限"
                      hint="每条线路最多发多少次"
                      :error="errorFor(displayedErrors, 'line_budget.requests')"
                    />
                    <NumberField
                      id="quality-line-tokens"
                      v-model="draft.line_budget.tokens"
                      label="每线令牌上限"
                      :error="errorFor(displayedErrors, 'line_budget.tokens')"
                    />
                    <NumberField
                      id="quality-line-cost"
                      v-model="draft.line_budget.cost_micros_cny"
                      label="每线费用上限（微元）"
                      :error="errorFor(displayedErrors, 'line_budget.cost_micros_cny')"
                    />
                  </div>
                </fieldset>

                <fieldset class="space-y-3">
                  <legend class="text-sm font-semibold">计划预算</legend>
                  <div class="grid gap-3 sm:grid-cols-3">
                    <NumberField
                      id="quality-plan-requests"
                      v-model="draft.plan_budget.requests"
                      label="计划请求上限"
                      hint="所有线路合计"
                      :error="errorFor(displayedErrors, 'plan_budget.requests')"
                    />
                    <NumberField
                      id="quality-plan-tokens"
                      v-model="draft.plan_budget.tokens"
                      label="计划令牌上限"
                      :error="errorFor(displayedErrors, 'plan_budget.tokens')"
                    />
                    <NumberField
                      id="quality-plan-cost"
                      v-model="draft.plan_budget.cost_micros_cny"
                      label="计划费用上限（微元）"
                      :error="errorFor(displayedErrors, 'plan_budget.cost_micros_cny')"
                    />
                  </div>
                </fieldset>

                <label class="flex items-start gap-2">
                  <Checkbox id="quality-cache-enabled" v-model="draft.cache_enabled" class="mt-0.5" />
                  <span>
                    <Label for="quality-cache-enabled">启用缓存策略</Label>
                    <span class="block text-xs text-muted-foreground">
                      缓存稳定性测项按这里的命中与延迟门槛判定；缺少服务商字段按未知处理。
                    </span>
                  </span>
                </label>

                <div v-if="draft.cache_enabled" class="grid gap-3 sm:grid-cols-2">
                  <NumberField
                    id="quality-cache-hits"
                    v-model="draft.cache_minimum_hits"
                    label="最小缓存命中次数"
                    hint="至少 1"
                    :error="errorFor(displayedErrors, 'cache_minimum_hits')"
                  />
                  <NumberField
                    id="quality-cache-latency"
                    v-model="draft.cache_maximum_latency_ms"
                    label="最大延迟（毫秒）"
                    hint="至少 1"
                    :error="errorFor(displayedErrors, 'cache_maximum_latency_ms')"
                  />
                </div>
              </section>

              <section v-else-if="step === 'review'" class="space-y-4">
                <Alert v-if="conflict" :variant="keyTaken ? 'destructive' : 'default'">
                  <Info class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
                  <div class="grid gap-1">
                    <AlertTitle>
                      {{ keyTaken ? '稳定键已被占用' : '版本冲突：草稿未被覆盖' }}
                    </AlertTitle>
                    <AlertDescription>
                      <template v-if="keyTaken">
                        这个稳定键在服务端已经存在。请更换稳定键，或关闭编辑器后从列表打开已有方案；
                        这里不会自动覆盖它。
                      </template>
                      <template v-else-if="needsProbe">
                        保存时服务端版本与打开时不一致，服务端内容没有被覆盖。请先显式读取服务端版本，
                        再决定是否用当前草稿重新提交。
                      </template>
                      <template v-else>
                        服务端现为 v{{ conflict.serverVersion }}。重新提交会以当前草稿创建
                        v{{ (conflict.serverVersion ?? 0) + 1 }}，不会自动合并。
                      </template>
                      <div
                        v-if="!keyTaken && needsProbe"
                        class="mt-2 flex flex-wrap gap-2"
                      >
                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          :disabled="saving"
                          @click="conflict && emit('probe-version', conflict.key)"
                        >
                          读取服务端版本
                        </Button>
                      </div>
                      <div v-if="keyTaken && mode === 'create'" class="mt-2">
                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          :disabled="saving"
                          @click="go('key')"
                        >
                          去修改稳定键
                        </Button>
                      </div>
                    </AlertDescription>
                  </div>
                </Alert>

                <PlanReviewSummary
                  :mode="mode"
                  :plan-key="
                    mode === 'create' ? draftKey : (plan?.key ?? draftKey)
                  "
                  :base-version="baseVersion"
                  :draft="draft"
                  @edit="onReviewEdit"
                />

                <div v-if="previewWarnings.length > 0" class="rounded-md border bg-muted/40 p-3 text-xs">
                  <p class="font-medium">提交前提醒</p>
                  <ul class="mt-1 list-disc space-y-0.5 pl-4 text-muted-foreground">
                    <li v-for="warning in previewWarnings" :key="warning">{{ warning }}</li>
                  </ul>
                </div>

                <p class="text-xs text-muted-foreground">
                  点“{{ mode === 'create' ? '创建方案' : '保存为新版本' }}”才会提交；之前各步的修改都只留在本地草稿。
                </p>
              </section>
            </div>

            <div ref="errorBox" tabindex="-1" class="outline-none">
              <Alert v-if="displayedErrors.length > 0" variant="destructive">
                <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
                <div class="grid gap-1">
                  <AlertTitle>有 {{ displayedErrors.length }} 项需要修正</AlertTitle>
                  <AlertDescription>
                    <ul class="space-y-1">
                      <li
                        v-for="group in errorGroups"
                        :key="group.step"
                        class="flex flex-wrap items-baseline gap-x-1.5 gap-y-1"
                      >
                        <span class="font-medium">{{ group.label }}：</span>
                        <span>{{ group.messages.slice(0, 2).join('；') }}</span>
                        <span v-if="group.messages.length > 2">
                          ；另有 {{ group.messages.length - 2 }} 项
                        </span>
                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          @click="fixGroup(group)"
                        >
                          去修改
                        </Button>
                      </li>
                    </ul>
                  </AlertDescription>
                </div>
              </Alert>
            </div>
          </div>
        </div>

        <footer class="flex shrink-0 flex-wrap items-center justify-between gap-2 border-t p-4">
          <Button type="button" variant="ghost" :disabled="saving" @click="onOpenChange(false)">
            取消
          </Button>
          <div class="flex flex-wrap items-center gap-2">
            <Button
              v-if="history.length > 0"
              type="button"
              variant="outline"
              :disabled="saving"
              @click="back"
            >
              <ArrowLeft aria-hidden="true" />
              上一步
            </Button>
            <Button
              v-if="isAdvanced"
              type="button"
              :disabled="saving"
              @click="returnToReview"
            >
              返回复核
            </Button>
            <Button
              v-else-if="step === 'review'"
              type="submit"
              :disabled="!canSubmit"
            >
              {{ saving ? '保存中…' : mode === 'create' ? '创建方案' : '保存为新版本' }}
            </Button>
            <Button v-else type="button" :disabled="saving" @click="next">
              下一步
              <ArrowRight aria-hidden="true" />
            </Button>
          </div>
        </footer>
      </form>
    </DialogContent>
  </Dialog>
</template>
