<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import { Info, TriangleAlert, X } from '@lucide/vue'
import type { fetchLines, LineItem } from '@/api/catalog'
import type { PlanDetail, PlanSpec } from '@/api/quality'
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
import {
  CHECK_KINDS,
  checkKindConfigured,
  checkKindLabel,
  planKeyError,
} from '@/lib/quality-format'
import CatalogLineSearch from './CatalogLineSearch.vue'
import NumberField from './NumberField.vue'

// 方案编辑器：
// - 新建发送 expected_version=0；编辑沿用“打开时实际读取”的版本。
// - 409 不覆盖服务端：草稿留在表单里，显式读取服务端版本后才允许按新版本重提。
// - 稳定键一旦保存不可更改；改内容或启停都会产生新版本。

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

const CHECK_MODES: { value: CheckMode; label: string }[] = [
  { value: 'off', label: '未使用' },
  { value: 'optional', label: '可选' },
  { value: 'required', label: '必测' },
]

const draft = ref<PlanDraft>(emptyDraft())
const draftKey = ref('')
const baseVersion = ref(0)
const errors = ref<DraftError[]>([])
const warnings = ref<string[]>([])
const errorBox = ref<HTMLElement | null>(null)

watch(
  () => props.open,
  (open) => {
    if (!open) {
      errors.value = []
      warnings.value = []
      return
    }
    initialize()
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
  errors.value = []
  warnings.value = []
}

const title = computed(() =>
  props.mode === 'edit' ? `编辑方案 v${baseVersion.value}` : '新建正式方案',
)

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

function addLine(line: LineItem) {
  if (draft.value.selections.some((selection) => selection.line_id === line.id)) return
  draft.value.selections.push(selectionFromLine(line))
  emit('line-picked', { line_id: line.id, name: line.model_name })
}

function removeLine(index: number) {
  draft.value.selections.splice(index, 1)
}

function setMode(check: CheckDraft, mode: CheckMode) {
  check.mode = mode
}

function kindNote(kind: CheckDraft['kind']): string {
  return CHECK_KINDS.find((item) => item.kind === kind)?.note ?? ''
}

function radioName(index: number, kind: CheckDraft['kind']): string {
  return `quality-check-${index}-${kind}`
}

function checkInputId(index: number, kind: CheckDraft['kind'], field: string): string {
  return `quality-check-${index}-${kind}-${field}`
}

function selectionError(selection: SelectionDraft): string | null {
  return (
    errorFor(errors.value, `selection.${selection.line_id}`) ??
    errorFor(errors.value, `selection.${selection.line_id}.checks`)
  )
}

function checkError(selection: SelectionDraft, check: CheckDraft): string | null {
  const prefix = `selection.${selection.line_id}.${check.kind}`
  return (
    errorFor(errors.value, `${prefix}.samples`) ??
    errorFor(errors.value, `${prefix}.minimum_samples`)
  )
}

function focusErrors() {
  void nextTick(() => {
    errorBox.value?.scrollIntoView?.({ block: 'nearest' })
    errorBox.value?.focus?.()
  })
}

function submit() {
  if (!canSubmit.value) return
  if (keyIssue.value) {
    errors.value = [{ field: 'key', message: keyIssue.value }]
    focusErrors()
    return
  }
  const result = buildSpec(draft.value)
  warnings.value = result.warnings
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
              新建以 expected_version=0 提交；保存后先保持停用，启用也是显式的新版本。
            </template>
            <template v-else>
              保存会创建新版本并废止旧排队；预算继续累计在稳定键上。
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

      <form
        class="min-h-0 flex-1 space-y-6 overflow-y-auto p-4"
        @submit.prevent="submit"
      >
        <section class="space-y-3">
          <h3 class="text-sm font-semibold">基本信息</h3>
          <div class="grid gap-1">
            <Label for="quality-plan-name">方案名称</Label>
            <Input
              id="quality-plan-name"
              v-model="draft.name"
              autocomplete="off"
              :aria-invalid="errorFor(errors, 'name') ? 'true' : undefined"
            />
            <p v-if="errorFor(errors, 'name')" class="text-xs text-danger">
              {{ errorFor(errors, 'name') }}
            </p>
          </div>

          <div v-if="mode === 'create'" class="grid gap-1">
            <Label for="quality-plan-key">稳定键</Label>
            <Input
              id="quality-plan-key"
              v-model="draftKey"
              autocomplete="off"
              placeholder="例如 text_availability_candy"
              :aria-invalid="keyIssue || errorFor(errors, 'key') ? 'true' : undefined"
            />
            <p class="text-xs text-muted-foreground">
              小写字母开头，只能包含小写字母、数字和下划线；保存后不可更改。
            </p>
            <p v-if="draftKey && keyIssue" class="text-xs text-danger">{{ keyIssue }}</p>
            <p v-else-if="errorFor(errors, 'key')" class="text-xs text-danger">
              {{ errorFor(errors, 'key') }}
            </p>
          </div>
          <p v-else class="text-xs text-muted-foreground">
            稳定键 <span class="font-mono">{{ draftKey }}</span> 不可更改。
          </p>

          <label class="flex items-start gap-2">
            <Checkbox id="quality-plan-enabled" v-model="draft.enabled" class="mt-0.5" />
            <span>
              <Label for="quality-plan-enabled">保存后启用</Label>
              <span class="block text-xs text-muted-foreground">
                停用的方案可以保存和读取，但不会产生可执行任务。
              </span>
            </span>
          </label>
        </section>

        <section class="space-y-3">
          <div class="flex flex-wrap items-baseline justify-between gap-2">
            <h3 class="text-sm font-semibold">线路与测项</h3>
            <span class="text-xs text-muted-foreground">
              已选 {{ draft.selections.length }} / 32 条
            </span>
          </div>
          <p class="text-xs text-muted-foreground">
            从目录检索并加入；线路身份只用服务端 <span class="font-mono">line_id</span> 与
            <span class="font-mono">group_id</span>。这不是 M1 的模拟试测队列。
          </p>

          <CatalogLineSearch :search="search" :selected="selectedIds" @pick="addLine" />

          <p v-if="errorFor(errors, 'selections')" class="text-xs text-danger">
            {{ errorFor(errors, 'selections') }}
          </p>

          <ul v-if="draft.selections.length > 0" class="space-y-3">
            <li
              v-for="(selection, index) in draft.selections"
              :key="selection.line_id"
              class="rounded-lg border bg-card"
            >
              <div class="flex flex-wrap items-start justify-between gap-2 border-b p-3">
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
                  @click="removeLine(index)"
                >
                  <X aria-hidden="true" />
                  移除
                </Button>
              </div>

              <p
                v-if="selectionError(selection)"
                class="border-b bg-danger-soft px-3 py-2 text-xs text-danger"
              >
                {{ selectionError(selection) }}
              </p>

              <div class="divide-y">
                <div
                  v-for="check in selection.checks"
                  :key="check.kind"
                  class="grid gap-2 p-3"
                >
                  <div class="grid gap-2 sm:grid-cols-[minmax(0,1fr)_auto] sm:items-start">
                    <div>
                      <p class="text-sm font-medium">{{ checkKindLabel(check.kind) }}</p>
                      <p class="text-xs text-muted-foreground">{{ kindNote(check.kind) }}</p>
                      <p
                        v-if="!checkKindConfigured(check.kind) && check.mode === 'required'"
                        class="text-xs text-warning"
                      >
                        执行器尚未接线；设为必测只会得到未配置，不能算通过。
                      </p>
                    </div>

                    <div class="flex flex-wrap items-center gap-2">
                      <fieldset class="flex items-center gap-1">
                        <legend class="sr-only">
                          {{ checkKindLabel(check.kind) }} 的测项选择
                        </legend>
                        <label
                          v-for="option in CHECK_MODES"
                          :key="option.value"
                          class="cursor-pointer"
                        >
                          <input
                            type="radio"
                            class="peer sr-only"
                            :name="radioName(index, check.kind)"
                            :value="option.value"
                            :checked="check.mode === option.value"
                            @change="setMode(check, option.value)"
                          />
                          <span
                            class="inline-flex min-h-9 items-center rounded-md border px-2.5 text-xs font-medium transition-colors peer-checked:border-primary peer-checked:bg-primary peer-checked:text-primary-foreground peer-focus-visible:outline-2 peer-focus-visible:outline-offset-2 peer-focus-visible:outline-ring"
                          >
                            {{ option.label }}
                          </span>
                        </label>
                      </fieldset>

                      <template v-if="check.mode !== 'off'">
                        <div class="flex items-center gap-1">
                          <Label
                            :for="checkInputId(index, check.kind, 'samples')"
                            class="text-xs text-muted-foreground"
                          >
                            样本
                          </Label>
                          <Input
                            :id="checkInputId(index, check.kind, 'samples')"
                            v-model="check.samples"
                            inputmode="numeric"
                            autocomplete="off"
                            class="w-16"
                          />
                        </div>
                        <div class="flex items-center gap-1">
                          <Label
                            :for="checkInputId(index, check.kind, 'minimum')"
                            class="text-xs text-muted-foreground"
                          >
                            最小
                          </Label>
                          <Input
                            :id="checkInputId(index, check.kind, 'minimum')"
                            v-model="check.minimum_samples"
                            inputmode="numeric"
                            autocomplete="off"
                            class="w-16"
                          />
                        </div>
                      </template>
                    </div>
                  </div>
                  <p v-if="checkError(selection, check)" class="text-xs text-danger">
                    {{ checkError(selection, check) }}
                  </p>
                </div>
              </div>
            </li>
          </ul>
        </section>

        <section class="space-y-3">
          <h3 class="text-sm font-semibold">执行参数</h3>
          <div class="grid gap-3 sm:grid-cols-2">
            <NumberField
              id="quality-rounds"
              v-model="draft.rounds"
              label="轮次（1–20）"
              :error="errorFor(errors, 'rounds')"
            />
            <NumberField
              id="quality-interval"
              v-model="draft.interval_seconds"
              label="轮间隔（秒）"
              hint="1–86,400"
              :error="errorFor(errors, 'interval_seconds')"
            />
            <NumberField
              id="quality-observation"
              v-model="draft.minimum_observation_seconds"
              label="最小观察窗（秒）"
              hint="0–604,800"
              :error="errorFor(errors, 'minimum_observation_seconds')"
            />
            <NumberField
              id="quality-sample-ms"
              v-model="draft.sample_observation_ms"
              label="样本观察时长（毫秒）"
              hint="不能超过整轮时限"
              :error="errorFor(errors, 'sample_observation_ms')"
            />
            <NumberField
              id="quality-periodic"
              v-model="draft.periodic_seconds"
              label="周期（秒）"
              hint="60–604,800；留空表示仅手动"
              :error="errorFor(errors, 'periodic_seconds')"
            />
            <NumberField
              id="quality-concurrency"
              v-model="draft.maximum_concurrency"
              label="计划并发"
              hint="1–8"
              :error="errorFor(errors, 'maximum_concurrency')"
            />
            <NumberField
              id="quality-round-requests"
              v-model="draft.round_requests"
              label="每轮请求数"
              hint="1–128"
              :error="errorFor(errors, 'round_requests')"
            />
            <NumberField
              id="quality-round-timeout"
              v-model="draft.round_timeout_seconds"
              label="整轮时限（秒）"
              hint="1–55"
              :error="errorFor(errors, 'round_timeout_seconds')"
            />
            <NumberField
              id="quality-request-timeout"
              v-model="draft.request_timeout_seconds"
              label="单请求时限（秒）"
              hint="1–10"
              :error="errorFor(errors, 'request_timeout_seconds')"
            />
          </div>
        </section>

        <section class="space-y-3">
          <h3 class="text-sm font-semibold">预算与缓存</h3>
          <div class="grid gap-3 sm:grid-cols-3">
            <NumberField
              id="quality-line-requests"
              v-model="draft.line_budget.requests"
              label="每线请求上限"
              :error="errorFor(errors, 'line_budget.requests')"
            />
            <NumberField
              id="quality-line-tokens"
              v-model="draft.line_budget.tokens"
              label="每线令牌上限"
              :error="errorFor(errors, 'line_budget.tokens')"
            />
            <NumberField
              id="quality-line-cost"
              v-model="draft.line_budget.cost_micros_cny"
              label="每线费用上限（微元）"
              :error="errorFor(errors, 'line_budget.cost_micros_cny')"
            />
            <NumberField
              id="quality-plan-requests"
              v-model="draft.plan_budget.requests"
              label="计划请求上限"
              :error="errorFor(errors, 'plan_budget.requests')"
            />
            <NumberField
              id="quality-plan-tokens"
              v-model="draft.plan_budget.tokens"
              label="计划令牌上限"
              :error="errorFor(errors, 'plan_budget.tokens')"
            />
            <NumberField
              id="quality-plan-cost"
              v-model="draft.plan_budget.cost_micros_cny"
              label="计划费用上限（微元）"
              :error="errorFor(errors, 'plan_budget.cost_micros_cny')"
            />
          </div>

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
              :error="errorFor(errors, 'cache_minimum_hits')"
            />
            <NumberField
              id="quality-cache-latency"
              v-model="draft.cache_maximum_latency_ms"
              label="最大延迟（毫秒）"
              :error="errorFor(errors, 'cache_maximum_latency_ms')"
            />
          </div>
        </section>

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
              <div v-if="!keyTaken && needsProbe" class="mt-2">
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
            </AlertDescription>
          </div>
        </Alert>

        <div ref="errorBox" tabindex="-1" class="outline-none">
          <Alert v-if="errors.length > 0" variant="destructive">
            <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
            <div class="grid gap-1">
              <AlertTitle>有 {{ errors.length }} 项需要修正</AlertTitle>
              <AlertDescription>
                <ul class="list-disc space-y-0.5 pl-4">
                  <li v-for="(error, index) in errors.slice(0, 6)" :key="`${error.field}-${index}`">
                    {{ error.message }}
                  </li>
                </ul>
                <p v-if="errors.length > 6" class="mt-1">
                  还有 {{ errors.length - 6 }} 项；修正后重新提交即可看到其余问题。
                </p>
              </AlertDescription>
            </div>
          </Alert>
        </div>

        <div v-if="warnings.length > 0" class="rounded-md border bg-muted/40 p-3 text-xs">
          <p class="font-medium">提交前提醒</p>
          <ul class="mt-1 list-disc space-y-0.5 pl-4 text-muted-foreground">
            <li v-for="warning in warnings" :key="warning">{{ warning }}</li>
          </ul>
        </div>

        <footer class="flex flex-wrap justify-end gap-2 border-t pt-4">
          <Button type="button" variant="ghost" :disabled="saving" @click="onOpenChange(false)">
            取消
          </Button>
          <Button type="submit" :disabled="!canSubmit">
            {{ saving ? '保存中…' : mode === 'create' ? '创建方案' : '保存为新版本' }}
          </Button>
        </footer>
      </form>
    </DialogContent>
  </Dialog>
</template>
