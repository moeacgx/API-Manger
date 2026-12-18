<script setup lang="ts">
import { computed, onActivated, onBeforeUnmount, onDeactivated, onMounted, ref, watch } from 'vue'
import type { LineItem } from '@/api/catalog'
import { QualityApiError, qualityApi, type CheckKind, type PlanDetail, type PlanSpec, type QualityApi, type QualityTarget, type QualityTargetOption, type QualityTargetPage } from '@/api/quality'
import type { QualityController } from '@/composables/useQuality'
import { hasLiveJobs } from '@/composables/useQuality'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { buildSpec, emptyDraft } from '@/lib/quality-draft'
import { describeQualityError } from '@/lib/quality-error'
import { describeReason, formatBudget, sourceCopy } from '@/lib/quality-format'
import { qualityTestFor } from '@/lib/quality-tests'

const props = defineProps<{
  quality: QualityController
  api?: QualityApi
  kind: CheckKind
  selectedKinds?: CheckKind[]
  initialTarget?: LineItem | null
  initialModelKey?: string | null
  reusePlan?: PlanDetail | null
  reuseNonce?: number
}>()
const emit = defineEmits<{
  'update:kind': [kind: CheckKind]
  'update:kinds': [kinds: CheckKind[]]
  'execution-context': [key: string | null]
  busy: [value: boolean]
}>()
const client = props.api ?? qualityApi
const checks = computed(() => [...new Set(props.selectedKinds?.length ? props.selectedKinds : [props.kind])].map(qualityTestFor))
const checkNames = computed(() => checks.value.map(item => item.label).join('、'))
const cacheSelected = computed(() => checks.value.some(item => item.kind === 'cache_stability'))
const query = ref(props.initialModelKey ?? '')
const page = ref<QualityTargetPage | null>(null)
const selectionOpen = ref(false)
const searching = ref(false)
const searchError = ref('')
const target = ref<QualityTarget | null>(null)
const selectedId = ref<string | null>(null)
const inspecting = ref(false)
const targetError = ref('')
const defaultsReady = ref(false)
const defaultsError = ref('')
const rounds = ref('1')
const interval = ref('1')
const observation = ref('0')
const samples = ref('1')
const planName = ref('')
const busy = ref(false)
const message = ref('')
let generation = 0
let searchGeneration = 0
let searchAbort: AbortController | null = null
let targetAbort: AbortController | null = null
let defaultsAbort: AbortController | null = null
let disposed = false
let initialized = false
let prepared: { key: string; spec: PlanSpec; signature: string; version: number | null; uncertain: boolean } | null = null
watch(busy, value => emit('busy', value), { flush: 'sync' })

const reason = computed(() => {
  const blocked = checks.value.find(check => check.blocker)
  if (blocked?.blocker) return blocked.blocker
  if (targetError.value) return targetError.value
  if (!selectedId.value) return '请选择目录中的测试对象。'
  if (inspecting.value) return '正在核对目标登记与权限…'
  if (!target.value) return '尚未取得有效目标登记，不能启动。'
  if (target.value.reason) {
    const copy = describeReason(target.value.reason)
    return `${copy.title}。${copy.detail}`
  }
  if (!defaultsReady.value) return defaultsError.value || '正在读取全局试测默认值…'
  return ''
})
const built = computed(() => {
  const current = target.value
  if (!current) return null
  const draft = emptyDraft()
  draft.name = planName.value.trim() || `${checkNames.value} ${current.model_name}`
  draft.rounds = rounds.value
  draft.interval_seconds = interval.value
  draft.minimum_observation_seconds = observation.value
  draft.maximum_concurrency = '1'
  draft.periodic_seconds = ''
  draft.round_requests = String(Number(samples.value) * checks.value.length)
  draft.cache_enabled = cacheSelected.value
  draft.selections = [{
    line_id: current.line_id, group_id: current.group_id,
    site_name: current.site_name, group_name: current.group_name,
    model_name: current.model_name, model_key: current.model_key, listed: current.listed,
    checks: checks.value.map(item => ({ kind: item.kind, mode: 'required' as const, samples: samples.value, minimum_samples: samples.value })),
  }]
  return buildSpec(draft)
})
const budgetError = computed(() => {
  if (!built.value?.ok || !target.value || target.value.reason) return ''
  const spec = built.value.spec
  const count = spec.rounds * spec.round_requests
  if (count > spec.line_budget.requests || count * (target.value.request_token_ceiling ?? Infinity) > spec.line_budget.tokens ||
      count * (target.value.request_cost_micros_cny ?? Infinity) > spec.line_budget.cost_micros_cny) {
    return '预计保守预留超过本次预算上限。请减少轮数或样本数，或在管理方案中明确配置预算。'
  }
  return ''
})
const validation = computed(() => built.value && !built.value.ok ? built.value.errors.map(e => e.message).join('。') : budgetError.value)
const disabled = computed(() => busy.value || props.quality.mutating.value || Boolean(reason.value || validation.value))
const saveDisabled = computed(() => busy.value || props.quality.mutating.value || !target.value || !defaultsReady.value || !built.value?.ok || Boolean(validation.value))
const budget = computed(() => built.value?.ok ? formatBudget(built.value.spec.line_budget) : '—')
const signature = computed(() => JSON.stringify([selectedId.value, target.value?.registration_version, checks.value.map(item => item.kind), rounds.value, interval.value, observation.value, samples.value]))
watch(signature, () => {
  generation++
  prepared = null
  message.value = ''
  emit('execution-context', null)
}, { flush: 'sync' })
watch(cacheSelected, enabled => { samples.value = enabled ? '3' : '1' })

async function loadDefaults() {
  defaultsAbort?.abort()
  const controller = new AbortController()
  defaultsAbort = controller
  defaultsReady.value = false
  defaultsError.value = ''
  try {
    if (!client.fetchPlanDefaults) throw new QualityApiError('failed')
    const value = await client.fetchPlanDefaults(controller.signal)
    if (disposed || controller.signal.aborted) return
    rounds.value = String(value.rounds)
    interval.value = String(value.interval_seconds)
    observation.value = String(value.minimum_observation_seconds)
    defaultsReady.value = true
  } catch (error) {
    if (!disposed && !controller.signal.aborted) defaultsError.value = `全局默认值读取失败。${describeQualityError(error).title}`
  }
}

async function search(nextPage = 1) {
  searchAbort?.abort()
  const controller = new AbortController()
  searchAbort = controller
  const seq = ++searchGeneration
  searching.value = true
  selectionOpen.value = true
  searchError.value = ''
  page.value = null
  try {
    if (!client.searchQualityTargets) throw new QualityApiError('failed')
    const value = await client.searchQualityTargets(query.value.trim(), nextPage, { signal: controller.signal })
    if (!disposed && seq === searchGeneration) page.value = value
  } catch (error) {
    if (!disposed && seq === searchGeneration && !controller.signal.aborted) searchError.value = describeQualityError(error).title
  } finally { if (!disposed && seq === searchGeneration) searching.value = false }
}

async function pick(line: Pick<QualityTargetOption, 'line_id'>) {
  if (busy.value) return
  targetAbort?.abort()
  const controller = new AbortController()
  targetAbort = controller
  selectedId.value = line.line_id
  target.value = null
  targetError.value = ''
  inspecting.value = true
  try {
    if (!client.fetchQualityTarget) throw new QualityApiError('failed')
    const value = await client.fetchQualityTarget(line.line_id, { signal: controller.signal })
    if (!disposed && !controller.signal.aborted && selectedId.value === line.line_id) {
      target.value = value
      props.quality.rememberLineNames({ [value.line_id]: `${value.site_name} / ${value.account_name ?? '账号归属未知'} / ${value.group_name} / ${value.model_name}` })
      selectionOpen.value = false
    }
  } catch (error) {
    if (!disposed && !controller.signal.aborted) targetError.value = describeQualityError(error).title
  } finally { if (!disposed && !controller.signal.aborted) inspecting.value = false }
}

function equalSpec(left: unknown, right: unknown): boolean {
  if (left === right) return true
  if (!left || !right || typeof left !== 'object' || typeof right !== 'object') return false
  const a = Object.entries(left), b = Object.entries(right)
  return a.length === b.length && a.every(([key, value]) => Object.prototype.hasOwnProperty.call(right, key) && equalSpec(value, (right as Record<string, unknown>)[key]))
}

async function perform(run: boolean) {
  const build = built.value
  if ((run ? disabled.value : saveDisabled.value) || !build?.ok || !target.value) return
  busy.value = true
  message.value = ''
  const context = generation
  const expected = target.value
  try {
    if (run && prepared?.version && props.quality.attempts.value[prepared.key]?.phase === 'unknown') {
      await props.quality.selectPlan(prepared.key)
      if (disposed || context !== generation) return
      emit('execution-context', prepared.key)
      await props.quality.replayExecution()
      return
    }
    if (!client.fetchQualityTarget) throw new QualityApiError('failed')
    const fresh = await client.fetchQualityTarget(expected.line_id)
    if (disposed || context !== generation) return
    if ((run && fresh.reason) || fresh.group_id !== expected.group_id || fresh.registration_version !== expected.registration_version || fresh.source !== expected.source) {
      target.value = fresh
      prepared = null
      message.value = '目标登记、权限或版本已变化，请核对当前条件后重新操作。'
      return
    }
    if (run && Object.values(props.quality.attempts.value).some(attempt => attempt.phase === 'unknown' || attempt.phase === 'sending')) {
      message.value = '已有未确认的执行。请在管理方案中处理原回执，不能换配置键重复提交。'
      return
    }
    if (run && Object.values(props.quality.operations.value).some(state => state.operation && hasLiveJobs(state.operation))) {
      message.value = '本次会话仍有排队或执行中的任务，请等待回执结束。'
      return
    }
    const spec = { ...build.spec, enabled: run, periodic_seconds: null }
    // Only an explicit Start creates an enabled, non-periodic execution configuration.
    // Save alone remains disabled and never enqueues anything.
    if (!prepared || prepared.signature !== signature.value || !equalSpec(prepared.spec, spec) ||
        (run && prepared.version && props.quality.attempts.value[prepared.key]?.phase === 'accepted')) {
      prepared = { key: `quick-${crypto.randomUUID()}`, spec, signature: signature.value, version: null, uncertain: false }
    }
    const pending = prepared
    if (pending.uncertain) {
      try {
        const existing = await client.fetchPlan(pending.key)
        if (!equalSpec(existing.spec, pending.spec)) throw new QualityApiError('conflict')
        pending.version = existing.version
        pending.uncertain = false
      } catch (error) {
        if (!(error instanceof QualityApiError && error.kind === 'not_found')) throw error
        pending.uncertain = false
      }
    }
    if (pending.version === null) {
      pending.uncertain = true
      const result = await props.quality.savePlan(pending.key, 0, pending.spec)
      if (!result.ok) {
        message.value = '配置保存未确认。再次点击会先读取同一配置键核对，不会另建重复配置。'
        return
      }
      pending.version = result.value.version
      pending.uncertain = false
    }
    if (disposed || context !== generation) return
    await props.quality.selectPlan(pending.key)
    if (disposed || context !== generation) return
    if (!run) {
      message.value = '已保存停用的非周期方案，可在管理方案中重新打开；没有启动测试。'
      return
    }
    emit('execution-context', pending.key)
    const version = pending.version
    if (version === null) throw new QualityApiError('invalid_response')
    const result = await props.quality.startExecution(pending.key, version)
    message.value = result.ok ? '执行已受理。是否运行及本轮结论请看回执，执行器仍校验精确方案批准与适配器。' : '执行未确认或被拒绝，请查看下方回执。'
    if (result.ok) void props.quality.refreshEvidence()
  } catch (error) {
    if (error instanceof QualityApiError && (error.kind === 'unauthorized' || error.kind === 'forbidden')) {
      target.value = null
      targetError.value = describeQualityError(error).title
    }
    if (!disposed) message.value = describeQualityError(error).title
  } finally { if (!disposed) busy.value = false }
}

async function applyReuse() {
  const plan = props.reusePlan
  if (!plan || busy.value) return
  const selection = plan.spec.selections[0]
  if (plan.spec.selections.length !== 1 || !selection || !selection.checks.length || selection.checks.some(check =>
    !check.required || check.samples !== selection.checks[0]!.samples || check.minimum_samples !== check.samples)) {
    message.value = '此方案包含多对象或自定义采样，请在管理方案中执行。'
    return
  }
  emit('update:kind', selection.checks[0]!.kind)
  emit('update:kinds', selection.checks.map(check => check.kind))
  await pick({ line_id: selection.line_id })
  rounds.value = String(plan.spec.rounds)
  interval.value = String(plan.spec.interval_seconds)
  observation.value = String(plan.spec.minimum_observation_seconds)
  samples.value = String(selection.checks[0]!.samples)
  planName.value = plan.spec.name
  message.value = '已复用对象、测项与节奏；快速入口沿用本页预算上限，不会启用原方案的周期。'
}
watch(() => props.reuseNonce, applyReuse)

let refreshedOperation: string | null = null
watch(() => props.quality.currentOperation.value.operation, operation => {
  if (operation && !hasLiveJobs(operation) && refreshedOperation !== operation.id) {
    refreshedOperation = operation.id
    void props.quality.refreshEvidence()
  }
})
onMounted(async () => {
  await loadDefaults()
  if (disposed) return
  if (props.reusePlan && props.reuseNonce) await applyReuse()
  else if (props.initialTarget) void pick({ line_id: props.initialTarget.id })
  if (query.value.trim()) void search()
  initialized = true
})
watch(() => props.initialTarget?.id, id => { if (id && !busy.value) void pick({ line_id: id }) })
watch(() => props.initialModelKey, value => { if (value && !busy.value) { query.value = value; void search() } })
onDeactivated(() => {
  generation++
  targetAbort?.abort()
  searchAbort?.abort()
  emit('execution-context', null)
})
onActivated(() => {
  if (initialized && inspecting.value && selectedId.value) void pick({ line_id: selectedId.value })
})
onBeforeUnmount(() => {
  disposed = true
  generation++
  searchAbort?.abort()
  targetAbort?.abort()
  defaultsAbort?.abort()
})
</script>

<template>
  <section class="space-y-3 rounded-lg border bg-card p-3" aria-labelledby="quick-test-heading">
    <div>
      <h2 id="quick-test-heading" class="text-sm font-semibold">{{ checkNames }}</h2>
      <details class="mt-1 text-xs text-muted-foreground">
        <summary class="cursor-pointer">测试说明</summary>
        <p v-for="item in checks" :key="item.kind" class="mt-1">{{ item.label }} · {{ item.description }} {{ item.requirements }}</p>
      </details>
    </div>
    <form class="flex flex-wrap items-end gap-2" @submit.prevent="search(1)">
      <div class="min-w-0 flex-1"><Label for="quick-search">站点、账号、上游组或模型</Label><Input id="quick-search" v-model="query" :disabled="busy" placeholder="搜索真实目录对象" /></div>
      <Button type="submit" variant="outline" :disabled="searching || busy">{{ searching ? '搜索中…' : query.trim() ? '搜索' : '浏览目录' }}</Button>
    </form>
    <p v-if="searchError" role="alert" class="text-sm text-danger">{{ searchError }} <Button variant="ghost" size="sm" @click="search(1)">重试搜索</Button></p>
    <div v-if="page && selectionOpen" class="space-y-2">
      <p v-if="!page.items.length" class="text-sm text-muted-foreground">没有匹配目录对象。可更换关键词，或到渠道管理核对账号与模型是否已登记。</p>
      <div class="grid gap-2 md:grid-cols-2">
        <button v-for="line in page.items" :key="line.line_id" type="button" :disabled="busy" :aria-pressed="selectedId === line.line_id" class="min-w-0 rounded-md border p-2 text-left text-xs focus-visible:outline-2 focus-visible:outline-ring" :class="selectedId === line.line_id ? 'border-primary bg-primary/5' : 'hover:bg-muted/40'" @click="pick(line)">
          <span class="block font-medium text-foreground">{{ line.model_name }} · {{ line.listed ? '模型线路已上架' : '模型线路未上架' }}</span>
          <span class="block break-words text-muted-foreground">{{ line.site_name }} / {{ line.account_name ?? '账号归属未知' }} / {{ line.group_name }}</span>
        </button>
      </div>
      <div class="flex items-center justify-between"><Button variant="ghost" size="sm" :disabled="page.page <= 1 || busy" @click="search(page!.page - 1)">上一页</Button><span class="text-xs text-muted-foreground">第 {{ page.page }} 页</span><Button variant="ghost" size="sm" :disabled="!page.has_more || busy" @click="search(page!.page + 1)">下一页</Button></div>
    </div>
    <div v-if="target" class="rounded-md border bg-muted/20 p-2 text-xs">
      <p class="font-medium break-words">已选 {{ target.site_name }} / {{ target.account_name ?? '账号归属未知' }} / {{ target.group_name }} / {{ target.model_name }}</p>
      <Button size="sm" variant="ghost" :disabled="busy" @click="search(1)">更换对象</Button>
      <p class="mt-1 text-muted-foreground">{{ target.source ? sourceCopy(target.source).text : '尚无试测登记' }}</p>
    </div>
    <div class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div><Label for="quick-rounds">实际轮数</Label><Input id="quick-rounds" v-model="rounds" type="number" min="1" max="20" :disabled="busy || !defaultsReady" /></div>
      <div><Label for="quick-samples">每项每轮样本</Label><Input id="quick-samples" v-model="samples" type="number" min="1" max="32" :disabled="busy" /></div>
      <div><Label for="quick-interval">轮间隔（秒）</Label><Input id="quick-interval" v-model="interval" type="number" min="1" max="86400" :disabled="busy || !defaultsReady" /></div>
      <div><Label for="quick-observation">最小观察窗（秒）</Label><Input id="quick-observation" v-model="observation" type="number" min="0" max="604800" :disabled="busy || !defaultsReady" /></div>
    </div>
    <p class="text-xs text-muted-foreground">每轮 {{ Number(samples) * checks.length }} 次请求 · 总预算 {{ budget }}。</p>
    <p v-if="reason || validation" role="status" class="text-sm text-warning">{{ reason || validation }} <Button v-if="defaultsError" variant="ghost" size="sm" @click="loadDefaults">重读默认值</Button><Button v-if="selectedId && targetError" variant="ghost" size="sm" @click="pick({ line_id: selectedId! })">重新核对目标</Button></p>
    <div class="flex flex-wrap items-end gap-2">
      <Button :disabled="disabled" @click="perform(true)">{{ busy ? '正在核对并提交…' : '开始测试' }}</Button>
      <div class="min-w-0 flex-1"><Label for="quick-plan-name">方案名称（保存时可改）</Label><Input id="quick-plan-name" v-model="planName" :disabled="busy" placeholder="可选，默认使用测项和模型名" /></div>
      <Button variant="outline" :disabled="saveDisabled" @click="perform(false)">保存为方案</Button>
    </div>
    <p class="text-xs text-muted-foreground">开始测试会发送请求，重测可能再次计费。仅保存方案可稍后执行。</p>
    <p v-if="message" role="status" class="text-sm">{{ message }}</p>
  </section>
</template>
