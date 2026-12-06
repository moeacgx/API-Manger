<script setup lang="ts">
import { computed } from 'vue'
import { FlaskConical, LoaderCircle, TriangleAlert } from '@lucide/vue'
import type { IntakeJob, JobEvidence } from '@/api/intake'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { HelpTip } from '@/components/ui/help'
import { describeIntakeError, isIntakeRetryable } from '@/lib/intake-error'
import { formatTimestamp } from '@/lib/catalog-format'
import {
  checkCopy,
  executorLabel,
  formatSnapshot,
  jobStatusGlyph,
  PASS_PENDING_TEXT,
  reasonList,
} from '@/lib/intake-format'

// 单模型任务证据：每条是“每测项每轮”一行。
// 单测项通过不代表整体提前通过；这里逐条展示，不做合并，也不伪造轮次汇总。
// 静态行只保留测项名和结果符号；状态、模拟标记、执行器、记录时间与方案版本
// 都在符号自身的说明里，悬停、键盘聚焦和手机点按都能读到。
const props = defineProps<{
  loading?: boolean
  error?: unknown
  job?: IntakeJob | null
}>()

const emit = defineEmits<{ retry: [] }>()

/** 按轮次分组，轮内按测项顺序保留后端顺序。 */
const rounds = computed(() => {
  const job = props.job
  if (!job) return []
  const byRound = new Map<number, JobEvidence[]>()
  for (const item of job.evidence) {
    const list = byRound.get(item.round) ?? []
    list.push(item)
    byRound.set(item.round, list)
  }
  return [...byRound.entries()]
    .sort((a, b) => a[0] - b[0])
    .map(([round, items]) => ({ round, items }))
})

function errorCopy() {
  return describeIntakeError(props.error)
}

/** 符号颜色只是辅助；形状和名称已经能区分状态。 */
function symbolTone(status: JobEvidence['status']): string {
  switch (status) {
    case 'passed_pending_confirmation':
      return 'text-success hover:text-success'
    case 'failed':
      return 'text-danger hover:text-danger'
    case 'blocked':
    case 'running':
      return 'text-warning hover:text-warning'
    case 'queued':
    case 'not_applicable':
      return 'text-muted-foreground'
  }
}

function isPass(item: JobEvidence): boolean {
  return item.status === 'passed_pending_confirmation'
}

/** 说明入口的名称：测项、结果，模拟证据只在这里标记。 */
function evidenceLabel(item: JobEvidence): string {
  const glyph = jobStatusGlyph(item.status)
  return item.simulated
    ? `${checkCopy(item.check)} · ${glyph.result}（模拟证据）`
    : `${checkCopy(item.check)} · ${glyph.result}`
}
</script>

<template>
  <div class="rounded-md border bg-card p-4">
    <div
      v-if="loading"
      role="status"
      class="flex items-center gap-2 text-sm text-muted-foreground"
    >
      <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
      正在载入逐轮证据…
    </div>

    <Alert v-else-if="error" variant="destructive">
      <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
      <div class="grid gap-1">
        <AlertTitle>{{ errorCopy().title }}</AlertTitle>
        <AlertDescription>{{ errorCopy().detail }}</AlertDescription>
        <div v-if="isIntakeRetryable(error)" class="mt-2">
          <Button variant="outline" size="sm" @click="emit('retry')">重试</Button>
        </div>
      </div>
    </Alert>

    <template v-else-if="job">
      <div class="flex flex-wrap items-center gap-x-4 gap-y-2 text-xs text-muted-foreground">
        <span class="inline-flex items-center gap-1.5 font-medium text-foreground">
          <FlaskConical class="size-3.5" aria-hidden="true" />
          {{ executorLabel(job) }}
        </span>
        <span>方案 {{ job.plan.key }} · v{{ job.plan.version }}</span>
        <span>倍率快照 {{ formatSnapshot(job.effective_multiplier) }}</span>
        <span>上限 {{ formatSnapshot(job.max_multiplier) }}</span>
        <span>{{ job.completed_rounds }}/{{ job.plan.rounds }} 轮</span>
      </div>

      <p v-if="job.status === 'passed_pending_confirmation'" class="mt-2 text-sm font-medium text-success">
        {{ PASS_PENDING_TEXT }}；未绑定、未同步到任何下游实例。
      </p>
      <p v-else-if="job.reasons.length" class="mt-2 text-sm" :class="job.status === 'failed' ? 'text-danger' : 'text-warning'">
        {{ job.status === 'not_applicable' ? '不适用原因' : '原因' }}：{{ reasonList(job.reasons) }}
      </p>
      <p v-if="job.conflicts.length" class="mt-1 text-sm text-warning">
        目标冲突：{{ job.conflicts.join('、') }}
      </p>
      <p v-if="job.simulated && job.label" class="mt-1 text-xs text-muted-foreground">
        {{ job.label }}
      </p>

      <div
        v-if="rounds.length === 0"
        class="mt-3 rounded-md border border-dashed p-4 text-sm text-muted-foreground"
      >
        还没有逐轮证据。任务可能仍在排队；被阻止的任务不会产生轮次。
      </div>

      <ol v-else class="mt-3 divide-y divide-border/70">
        <li
          v-for="group in rounds"
          :key="group.round"
          data-testid="job-round"
          class="py-2 first:pt-0 last:pb-0"
        >
          <p class="text-xs font-semibold text-muted-foreground">第 {{ group.round }} 轮</p>

          <ul class="mt-1 grid gap-0.5">
            <li
              v-for="item in group.items"
              :key="`${item.round}-${item.check}-${item.recorded_at ?? ''}`"
              data-testid="round-check"
              class="flex items-start justify-between gap-2 py-1"
            >
              <div class="min-w-0 flex-1">
                <p class="text-sm text-foreground [overflow-wrap:anywhere]">
                  {{ checkCopy(item.check) }}
                </p>
                <p
                  v-if="item.reason"
                  class="text-xs [overflow-wrap:anywhere]"
                  :class="item.status === 'failed' ? 'text-danger' : 'text-muted-foreground'"
                >
                  {{ item.reason }}
                </p>
              </div>

              <div class="flex shrink-0 items-center gap-1.5">
                <span
                  v-if="!isPass(item)"
                  class="text-xs"
                  :class="item.status === 'failed' ? 'text-danger' : item.status === 'blocked' || item.status === 'running' ? 'text-warning' : 'text-muted-foreground'"
                >
                  {{ jobStatusGlyph(item.status).result }}
                </span>
                <!-- 结果符号本身就是说明入口：状态、模拟标记、执行器、记录时间与实际方案版本。 -->
                <HelpTip :label="evidenceLabel(item)" :class="symbolTone(item.status)">
                  <template #icon>
                    <component :is="jobStatusGlyph(item.status).icon" class="size-4" aria-hidden="true" />
                  </template>
                  <div class="grid gap-1">
                    <p class="font-medium text-foreground">{{ evidenceLabel(item) }}</p>
                    <p>{{ item.simulated ? '模拟证据，不是真实模型请求。' : '该结果未被标记为模拟。' }}</p>
                    <p>执行器 {{ item.executor }}</p>
                    <p>记录于 {{ formatTimestamp(item.recorded_at) }}</p>
                    <p>方案 v{{ item.plan_version }}</p>
                  </div>
                </HelpTip>
                <span v-if="isPass(item)" class="sr-only">通过</span>
              </div>
            </li>
          </ul>
        </li>
      </ol>
    </template>
  </div>
</template>
