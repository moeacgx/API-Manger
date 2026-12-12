<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { LoaderCircle, ShieldQuestion, TriangleAlert } from '@lucide/vue'
import type { IntakeApi, TestCheck, TestPlan } from '@/api/intake'
import { intakeApi } from '@/api/intake'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { useIntake } from '@/composables/useIntake'
import { checkCopy, formatSnapshot, reasonList } from '@/lib/intake-format'
import { describeIntakeError } from '@/lib/intake-error'

// 目录模型行的“加入试测”：先调用与规则试测相同的后端资格检查，
// 通过后才选择测试方案入队；界面不自行判断资格。
const props = defineProps<{
  open: boolean
  lineId: string
  modelName: string
  modelKey: string
  /** 可选倍率上限；留空表示按目录当前报价检查。 */
  maxMultiplier?: string | null
  /** 组件测试注入；生产里使用同源客户端。 */
  api?: IntakeApi
}>()

const emit = defineEmits<{
  'update:open': [open: boolean]
  enqueued: []
}>()

const client = computed(() => props.api ?? intakeApi)

const { eligibility, mutating, checkEligibility, closeEligibility, createManualJobs, notice } = useIntake({
  api: props.api,
  autoLoad: false,
})

const CHECKS: TestCheck[] = ['availability', 'text_authenticity']
const planKey = ref('m1_simulation')
const planVersion = ref('1')
const rounds = ref('3')
const checks = ref<TestCheck[]>(['availability', 'text_authenticity'])
const planError = ref<string | null>(null)
const resultText = ref<string | null>(null)
const resultTone = ref<'success' | 'warning' | 'error'>('success')

const ready = computed(() => (eligibility.value.phase === 'ready' ? eligibility.value.result : null))
const max = computed(() => props.maxMultiplier ?? null)

watch(
  () => props.open,
  (open) => {
    if (!open) {
      closeEligibility()
      resultText.value = null
      planError.value = null
      return
    }
    void checkEligibility(props.lineId, props.modelName, max.value)
  },
  // 对话框可能在已打开状态下被挂载（例如直接从目录行打开），此时也要立即检查。
  { immediate: true },
)

function toggleCheck(check: TestCheck) {
  checks.value = checks.value.includes(check)
    ? checks.value.filter((item) => item !== check)
    : [...checks.value, check]
}

function buildPlan(): TestPlan | null {
  const version = Number(planVersion.value)
  const roundCount = Number(rounds.value)
  if (!planKey.value.trim()) {
    planError.value = '填写测试方案键。'
    return null
  }
  if (!Number.isInteger(version) || version < 1) {
    planError.value = '方案版本必须是大于零的整数。'
    return null
  }
  if (!Number.isInteger(roundCount) || roundCount < 1 || roundCount > 20) {
    planError.value = '轮数必须是 1–20 的整数。'
    return null
  }
  if (checks.value.length === 0) {
    planError.value = '至少选择一个测项。'
    return null
  }
  planError.value = null
  return {
    key: planKey.value.trim(),
    version,
    executor: 'deterministic_simulation',
    rounds: roundCount,
    checks: [...checks.value],
  }
}

// 回执判定只认恰好一条、带明确线路身份、且就是本次提交线路的结果；
// 空、缺字段、异线、重复、多项或互相矛盾的回执都不能宣布已建、排除或重复。
type ReceiptVerdict =
  | { kind: 'created' }
  | { kind: 'duplicate' }
  | { kind: 'excluded'; reasons: string[]; conflicts: string[] }
  | { kind: 'unknown' }

const UNKNOWN_RECEIPT: ReceiptVerdict = { kind: 'unknown' }

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null
}

function stringList(value: unknown): string[] {
  return Array.isArray(value) ? value.filter((item): item is string => typeof item === 'string') : []
}

function judgeReceipt(value: unknown, lineId: string): ReceiptVerdict {
  if (!isRecord(value)) return UNKNOWN_RECEIPT
  const { items, excluded } = value
  if (!Array.isArray(items) || !Array.isArray(excluded)) return UNKNOWN_RECEIPT
  if (items.length + excluded.length !== 1) return UNKNOWN_RECEIPT
  if (items.length === 1) {
    const entry: unknown = items[0]
    if (!isRecord(entry) || typeof entry.created !== 'boolean') return UNKNOWN_RECEIPT
    const job = entry.job
    if (!isRecord(job) || !isRecord(job.candidate) || job.candidate.line_id !== lineId) {
      return UNKNOWN_RECEIPT
    }
    return { kind: entry.created ? 'created' : 'duplicate' }
  }
  const entry: unknown = excluded[0]
  if (!isRecord(entry) || entry.line_id !== lineId) return UNKNOWN_RECEIPT
  return { kind: 'excluded', reasons: stringList(entry.reasons), conflicts: stringList(entry.conflicts) }
}

async function submit() {
  const plan = buildPlan()
  if (!plan || !max.value) return
  // 回执绑定本次请求提交时的线路，之后属性变化不改变判定对象。
  const submittedLineId = props.lineId
  const result = await createManualJobs([submittedLineId], max.value, plan)
  if (!result.ok) {
    resultTone.value = 'error'
    resultText.value = describeIntakeError(result.error).detail
    return
  }
  const verdict = judgeReceipt(result.value, submittedLineId)
  if (verdict.kind === 'excluded') {
    const reasons = verdict.reasons.length ? reasonList(verdict.reasons) : '服务端未给出原因'
    const conflicts = verdict.conflicts.length ? `；冲突：${verdict.conflicts.join('、')}` : ''
    resultTone.value = 'warning'
    resultText.value = `服务端排除了该线路，没有创建任务：${reasons}${conflicts}。`
    return
  }
  if (verdict.kind === 'duplicate') {
    resultTone.value = 'warning'
    resultText.value = '该模型已按同一方案与倍率上限入队，没有创建重复任务。'
    return
  }
  if (verdict.kind === 'unknown') {
    resultTone.value = 'warning'
    resultText.value =
      '回执里没有恰好一条明确属于该线路的结果，无法确认是否已入队、已排除或重复；请到试测队列核对，不要直接重复提交。'
    return
  }
  resultTone.value = 'success'
  resultText.value = '已为该模型创建独立任务；通过后只进入待管理员确认。'
  emit('enqueued')
}

const chipClass =
  'inline-flex min-h-9 items-center gap-1.5 rounded-full border border-border bg-card px-3 py-1 text-sm text-foreground transition-colors hover:bg-accent hover:text-accent-foreground aria-pressed:border-primary aria-pressed:bg-accent aria-pressed:text-accent-foreground'
</script>

<template>
  <Dialog :open="open" @update:open="emit('update:open', $event)">
    <DialogContent class="w-[min(94vw,34rem)]">
      <div class="grid gap-4 p-5">
        <header class="grid gap-1">
          <DialogTitle>手动加入试测</DialogTitle>
          <DialogDescription>
            资格检查与规则试测使用同一个后端入口。这里只创建单模型任务，不会绑定或同步到下游。
          </DialogDescription>
        </header>

        <div class="rounded-md border bg-muted/40 p-3">
          <p class="text-sm font-medium">{{ modelName }}</p>
          <p class="font-mono text-xs break-all text-muted-foreground">{{ modelKey }}</p>
        </div>

        <div v-if="eligibility.phase === 'loading'" role="status" class="flex items-center gap-2 text-sm text-muted-foreground">
          <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
          正在检查资格…
        </div>

        <Alert v-else-if="eligibility.phase === 'error'" variant="destructive">
          <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
          <div class="grid gap-1">
            <AlertTitle>{{ describeIntakeError(eligibility.error).title }}</AlertTitle>
            <AlertDescription>{{ describeIntakeError(eligibility.error).detail }}</AlertDescription>
            <div class="mt-2">
              <Button variant="outline" size="sm" @click="checkEligibility(lineId, modelName, max)">重新检查</Button>
            </div>
          </div>
        </Alert>

        <div v-else-if="ready" class="grid gap-3">
          <div class="flex flex-wrap items-center gap-2">
            <Badge :variant="ready.eligible ? 'success' : 'warning'">
              <ShieldQuestion aria-hidden="true" />
              {{ ready.eligible ? '资格检查通过' : '不符合入队条件' }}
            </Badge>
            <span class="text-xs text-muted-foreground">当前折算倍率 {{ formatSnapshot(ready.effective_multiplier) }}</span>
          </div>

          <ul v-if="ready.reasons.length" class="grid gap-1 rounded-md border border-warning/40 bg-warning-soft p-3">
            <li v-for="code in ready.reasons" :key="code" class="text-xs leading-relaxed">
              <span class="font-medium">{{ reasonList([code]) }}</span>
              <span class="ml-1 text-muted-foreground">{{ code }}</span>
            </li>
          </ul>

          <fieldset class="grid gap-2 rounded-md border p-3">
            <legend class="px-1 text-sm font-medium">测试方案</legend>
            <div class="grid gap-2 sm:grid-cols-[minmax(0,1fr)_5rem_5rem]">
              <div class="grid gap-1">
                <Label for="manual-plan-key">方案键</Label>
                <Input id="manual-plan-key" v-model="planKey" autocomplete="off" spellcheck="false" />
              </div>
              <div class="grid gap-1">
                <Label for="manual-plan-version">版本</Label>
                <Input id="manual-plan-version" v-model="planVersion" inputmode="numeric" autocomplete="off" />
              </div>
              <div class="grid gap-1">
                <Label for="manual-plan-rounds">轮数</Label>
                <Input id="manual-plan-rounds" v-model="rounds" inputmode="numeric" autocomplete="off" />
              </div>
            </div>
            <div class="flex flex-wrap gap-2" role="group" aria-label="测试测项">
              <button
                v-for="check in CHECKS"
                :key="check"
                type="button"
                :class="chipClass"
                :aria-pressed="checks.includes(check)"
                @click="toggleCheck(check)"
              >
                {{ checkCopy(check) }}
              </button>
            </div>
            <p v-if="planError" class="text-xs text-danger">{{ planError }}</p>
            <p v-if="!max" class="text-xs text-danger">
              缺少倍率上限：手动入队需要与规则试测相同的上限口径。
            </p>
          </fieldset>

          <Alert v-if="resultText" :variant="resultTone === 'error' ? 'destructive' : 'default'">
            <AlertDescription>{{ resultText }}</AlertDescription>
          </Alert>
          <p v-if="notice" class="text-xs text-muted-foreground">{{ notice.text }}</p>
        </div>

        <footer class="flex flex-wrap justify-end gap-2">
          <DialogClose as-child>
            <Button variant="ghost" type="button">关闭</Button>
          </DialogClose>
          <Button type="button" :disabled="!ready?.eligible || !max || mutating" @click="submit">
            <LoaderCircle v-if="mutating" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
            加入试测
          </Button>
        </footer>
      </div>
    </DialogContent>
  </Dialog>
</template>
