<script setup lang="ts">
import { computed } from 'vue'
import { FlaskConical, LoaderCircle, TriangleAlert } from '@lucide/vue'
import type { IntakeJob, JobEvidence } from '@/api/intake'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { describeIntakeError, isIntakeRetryable } from '@/lib/intake-error'
import { formatTimestamp } from '@/lib/catalog-format'
import {
  checkCopy,
  executorLabel,
  formatSnapshot,
  jobStatusCopy,
  PASS_PENDING_TEXT,
  reasonList,
} from '@/lib/intake-format'

// 单模型任务证据：每条是“每测项每轮”一行。
// 单测项通过不代表整体提前通过；这里逐条展示，不做合并。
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

      <ol v-else class="mt-3 grid gap-2">
        <li
          v-for="group in rounds"
          :key="group.round"
          class="rounded-md border p-3"
          :class="group.items.some((item) => item.status === 'failed') ? 'border-danger/40 bg-danger-soft/40' : ''"
        >
          <div class="flex flex-wrap items-center gap-x-3 gap-y-1">
            <p class="text-sm font-semibold">第 {{ group.round }} 轮</p>
            <span class="text-xs text-muted-foreground">方案 v{{ group.items[0]!.plan_version }}</span>
          </div>

          <dl class="mt-2 grid gap-2">
            <div
              v-for="item in group.items"
              :key="`${item.round}-${item.check}-${item.recorded_at ?? ''}`"
              class="grid gap-1 rounded border border-border/70 bg-card/60 p-2 sm:grid-cols-[7rem_minmax(0,1fr)]"
            >
              <dt class="text-xs font-medium text-foreground">
                {{ checkCopy(item.check) }}
                <Badge :variant="jobStatusCopy(item.status).tone" class="mt-1 px-2 py-0 text-xs">
                  {{ jobStatusCopy(item.status).text }}
                </Badge>
              </dt>
              <dd class="grid gap-0.5 text-xs">
                <p v-if="item.reason" :class="item.status === 'failed' ? 'text-danger' : 'text-muted-foreground'">
                  {{ item.reason }}
                </p>
                <p class="text-muted-foreground">
                  模拟证据 · {{ item.executor }} · {{ formatTimestamp(item.recorded_at) }}
                </p>
              </dd>
            </div>
          </dl>
        </li>
      </ol>
    </template>
  </div>
</template>
