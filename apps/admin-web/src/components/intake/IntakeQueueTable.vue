<script setup lang="ts">
import { computed } from 'vue'
import { ChevronDown, ClipboardList, LoaderCircle, TriangleAlert } from '@lucide/vue'
import type { ApprovalDecision, IntakeJob } from '@/api/intake'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import type { ApprovalState, ListState } from '@/composables/useIntake'
import { describeIntakeError, isIntakeRetryable } from '@/lib/intake-error'
import {
  executorLabel,
  formatJobTimestamp,
  formatRounds,
  formatSnapshot,
  jobGroupName,
  jobModelName,
  jobRuleLabel,
  jobSiteName,
  jobStatusCopy,
  reasonList,
} from '@/lib/intake-format'
import JobRounds from './JobRounds.vue'
import JobApprovalPanel from './JobApprovalPanel.vue'

// 队列是密集表格：一行一个模型任务，展开行显示逐轮证据。
// 同一分组的两个模型各自一行，不会被合并成一个结果。
const props = defineProps<{
  state: ListState<IntakeJob>
  expandedId: string | null
  details: Record<string, IntakeJob>
  detailLoadingId: string | null
  detailError: unknown
  hasFilters: boolean
  approvals?: Record<string, ApprovalState>
  approvalCandidateId?: string | null
  roleHint?: string | null
}>()

const emit = defineEmits<{
  toggle: [id: string]
  retry: []
  'retry-detail': [id: string]
  'clear-filters': []
  'load-approval': [id: string]
  'decide-approval': [id: string, decision: ApprovalDecision, expectedVersion: number]
}>()

const rows = computed(() => props.state.items)
const approvalStates = computed(() => props.approvals ?? {})

function errorCopy() {
  return describeIntakeError(props.state.error)
}
</script>

<template>
  <div :aria-busy="state.phase === 'loading'" class="space-y-3">
    <p v-if="state.phase === 'idle'" class="rounded-lg border bg-card p-4 text-sm">
      尚未读取：这里显示同源后端返回的试测队列。
    </p>

    <div
      v-else-if="state.phase === 'loading'"
      role="status"
      class="flex items-center gap-2 rounded-lg border bg-card p-4 text-sm text-muted-foreground"
    >
      <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
      正在载入试测队列…
    </div>

    <Alert v-else-if="state.phase === 'error'" variant="destructive">
      <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
      <div class="grid gap-1">
        <AlertTitle>{{ errorCopy().title }}</AlertTitle>
        <AlertDescription>{{ errorCopy().detail }}</AlertDescription>
        <div v-if="isIntakeRetryable(state.error)" class="mt-2">
          <Button variant="outline" size="sm" @click="emit('retry')">重试</Button>
        </div>
      </div>
    </Alert>

    <div
      v-else-if="rows.length === 0"
      class="rounded-lg border border-dashed bg-card p-8 text-center"
    >
      <ClipboardList class="mx-auto size-6 text-muted-foreground" aria-hidden="true" />
      <p class="mt-2 font-medium">队列里没有任务</p>
      <p class="mx-auto mt-1 max-w-prose text-sm text-muted-foreground">
        {{
          hasFilters
            ? '当前规则、站点、状态或来源筛选没有命中任务。'
            : '还没有入队记录；在规则页预览并确认可入队的模型，或在渠道目录里手动加入试测。'
        }}
      </p>
      <Button v-if="hasFilters" variant="outline" class="mt-4" @click="emit('clear-filters')">
        清除筛选
      </Button>
    </div>

    <div v-else class="overflow-x-auto rounded-lg border bg-card">
      <table
        data-testid="queue-table"
        class="w-full min-w-[52rem] border-collapse text-sm"
      >
        <caption class="sr-only">
          试测队列：每个模型线路独立一行；展开行显示每测项每轮的证据与失败原因。
          达标只表示模拟测试通过并等待管理员确认，不代表已入库或已同步。
        </caption>
        <thead>
          <tr class="border-b bg-muted/60 text-left text-xs text-muted-foreground">
            <th scope="col" class="w-10 px-2 py-2"><span class="sr-only">展开</span></th>
            <th scope="col" class="px-3 py-2 font-medium">模型</th>
            <th scope="col" class="px-3 py-2 font-medium">来源</th>
            <th scope="col" class="px-3 py-2 font-medium">站点与分组</th>
            <th scope="col" class="px-3 py-2 font-medium">倍率</th>
            <th scope="col" class="px-3 py-2 font-medium">方案</th>
            <th scope="col" class="px-3 py-2 font-medium">轮次</th>
            <th scope="col" class="px-3 py-2 font-medium">状态</th>
            <th scope="col" class="px-3 py-2 font-medium">创建时间</th>
          </tr>
        </thead>
        <tbody>
          <template v-for="job in rows" :key="job.id">
            <tr class="border-b align-top last:border-b-0">
              <td class="px-2 py-2">
                <button
                  type="button"
                  class="grid size-8 place-items-center rounded-md text-muted-foreground hover:bg-accent hover:text-accent-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                  :aria-expanded="expandedId === job.id"
                  :aria-label="`${expandedId === job.id ? '收起' : '展开'} ${jobModelName(job)} 的逐轮结果`"
                  @click="emit('toggle', job.id)"
                >
                  <ChevronDown
                    class="size-4 transition-transform motion-reduce:transition-none"
                    :class="expandedId === job.id ? 'rotate-180' : ''"
                    aria-hidden="true"
                  />
                </button>
              </td>
              <td class="px-3 py-2">
                <p class="font-medium text-foreground">{{ jobModelName(job) }}</p>
                <p class="font-mono text-xs break-all text-muted-foreground">{{ job.candidate.model_key }}</p>
              </td>
              <td class="px-3 py-2 text-xs">
                {{ jobRuleLabel(job) }}
                <span class="block text-muted-foreground">{{ executorLabel(job) }}</span>
              </td>
              <td class="px-3 py-2">
                <p>{{ jobSiteName(job) }}</p>
                <p class="text-xs text-muted-foreground">{{ jobGroupName(job) }}</p>
              </td>
              <td class="px-3 py-2 tabular-nums">
                {{ formatSnapshot(job.effective_multiplier) }}
                <span class="block text-xs text-muted-foreground">上限 {{ formatSnapshot(job.max_multiplier) }}</span>
              </td>
              <td class="px-3 py-2 text-xs">
                v{{ job.plan.version }}
                <span class="block text-muted-foreground">{{ job.plan.rounds }} 轮</span>
              </td>
              <td class="px-3 py-2 text-xs tabular-nums">{{ formatRounds(job) }}</td>
              <td class="px-3 py-2">
                <Badge :variant="jobStatusCopy(job.status).tone">
                  {{ jobStatusCopy(job.status).text }}
                </Badge>
                <p v-if="job.reasons.length" class="mt-1 max-w-56 text-xs text-muted-foreground">
                  {{ reasonList(job.reasons) }}
                </p>
              </td>
              <td class="px-3 py-2 text-xs text-muted-foreground">
                {{ formatJobTimestamp(job) }}
              </td>
            </tr>
            <tr v-if="expandedId === job.id" class="border-b bg-muted/20 last:border-b-0">
              <td colspan="9" class="px-3 py-3">
                <JobRounds
                  :job="details[job.id] ?? null"
                  :loading="detailLoadingId === job.id"
                  :error="detailError"
                  @retry="emit('retry-detail', job.id)"
                />
                <JobApprovalPanel
                  v-if="job.source === 'rule'"
                  :job="details[job.id] ?? job"
                  :state="approvalStates[job.id] ?? null"
                  :can-decide="approvalCandidateId === job.id"
                  :role-hint="roleHint ?? null"
                  @load="emit('load-approval', job.id)"
                  @decide="(decision, version) => emit('decide-approval', job.id, decision, version)"
                />
              </td>
            </tr>
          </template>
        </tbody>
      </table>
    </div>
  </div>
</template>
