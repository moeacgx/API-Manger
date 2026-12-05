<script setup lang="ts">
import { computed } from 'vue'
import { ClipboardCheck, Info, LoaderCircle, ShieldAlert, TriangleAlert } from '@lucide/vue'
import type { PendingApprovals, PendingJob } from '@/api/operations'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import type { TodoDetailState } from '@/composables/useOperationsTodos'
import { jobGroupName, jobModelName, jobSiteName, jobStatusCopy } from '@/lib/intake-format'
import { pendingReasonCopy } from './format'

// 待办：以服务端权威待复核结果为起点，不是全局待办总数。
// - 有范围但读取失败/无范围：暂不可核对，明确不是“没有待办”。
// - ready_to_review：有界扫描，已检查/省略/截断各自说明，返回条数不等于待办总数。
// - 首屏只对有界条目读详情（名称来自同源 GET /intake/jobs/{id} 并与待办逐项核对）；
//   点任一条按精确 job_id 直达试测队列并展开，不自动审批。

type TodoState = 'loading' | 'unavailable' | 'ready'
type TodoReason = 'no-scope' | 'load-error' | null

const props = defineProps<{
  state: TodoState
  reason: TodoReason
  pending: PendingApprovals | null
  details: Record<string, TodoDetailState>
}>()
const emit = defineEmits<{ openIntake: []; openJob: [id: string] }>()

const reason = computed(() => (props.pending ? pendingReasonCopy(props.pending.reason) : null))

function detailOf(job: PendingJob): TodoDetailState {
  return props.details[job.job_id] ?? { phase: 'idle', job: null, error: null }
}

function canOpen(job: PendingJob): string {
  const detail = detailOf(job)
  if (detail.phase === 'ready' && detail.job) {
    return `${jobModelName(detail.job)} · ${jobSiteName(detail.job)} · ${jobGroupName(detail.job)}`
  }
  return job.job_id
}
</script>

<template>
  <section class="min-w-0 space-y-3 rounded-lg border bg-card p-4" aria-labelledby="ops-todo-heading" data-testid="ops-pending">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <h3 id="ops-todo-heading" class="flex items-center gap-2 text-sm font-semibold">
        <ClipboardCheck class="size-4" aria-hidden="true" />
        待办
      </h3>
      <p class="text-xs text-muted-foreground">模拟通过、等待人工确认的入库任务</p>
    </div>

    <!-- 暂不可核对：无授权范围或读取失败。与“真正无待办”明确区分。 -->
    <p v-if="state === 'loading'" role="status" class="flex items-center gap-2 text-sm text-muted-foreground" data-testid="ops-todo-loading">
      <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
      正在核对待办…
    </p>

    <Alert v-else-if="state === 'unavailable'" variant="warning" data-state="unverifiable" data-testid="ops-todo-unverifiable">
      <TriangleAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
      <AlertDescription>
        <template v-if="reason === 'no-scope'">
          当前账号没有可用的已授权用途与模型范围，暂不可核对待办。这不等于没有待办。
        </template>
        <template v-else>
          运营数据读取失败，暂不可核对待办。可以稍后重新读取；这不是“没有待办”。
        </template>
      </AlertDescription>
    </Alert>

    <template v-else-if="pending">
      <Alert v-if="pending.state === 'forbidden'" variant="warning" data-state="forbidden">
        <ShieldAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
        <AlertDescription>
          当前账号没有审批绑定权限，或没有对应实例的授权，所以这里没有扫描任何任务。
          这不是“没有待办”。
        </AlertDescription>
      </Alert>

      <Alert v-else-if="pending.state === 'unavailable'" variant="warning" data-state="unavailable">
        <TriangleAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
        <AlertDescription>{{ reason ?? '待复核暂时无法读取。' }}</AlertDescription>
      </Alert>

      <template v-else>
        <p class="text-sm" data-testid="ops-pending-summary">
          本次检查了 {{ pending.scanned }} 条候选，其中 {{ pending.items.length }} 条可以打开复核，
          {{ pending.omitted }} 条被省略。
        </p>
        <Alert v-if="pending.truncated" variant="warning" data-state="truncated">
          <Info class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
          <AlertDescription>
            检查数量已达 50 条上限，仍可能有没有检查到的待审批任务。这里不是待办总数，也不能据此认为已经处理完。
          </AlertDescription>
        </Alert>
        <p v-if="reason" class="text-xs leading-relaxed text-muted-foreground" data-state="omitted">{{ reason }}</p>

        <p v-if="pending.items.length === 0" class="rounded-md border border-dashed p-3 text-sm text-muted-foreground" data-state="no-items">
          本次核对没有可打开复核的任务。已检查的范围有限，这不等于所有渠道都没有待办。
        </p>
        <ul v-else class="space-y-2" aria-label="待人工确认的入库任务">
          <li v-for="job in pending.items" :key="job.job_id">
            <button
              type="button"
              class="flex min-h-11 w-full min-w-0 flex-col items-start gap-1 rounded-md border p-2.5 text-left text-sm transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
              :data-job-id="job.job_id"
              @click="emit('openJob', job.job_id)"
            >
              <span class="flex w-full flex-wrap items-center gap-2">
                <span class="font-medium break-all">{{ canOpen(job) }}</span>
                <Badge
                  v-if="detailOf(job).phase === 'ready' && detailOf(job).job"
                  :variant="jobStatusCopy(detailOf(job).job!.status).tone"
                  data-testid="ops-todo-status"
                >
                  {{ jobStatusCopy(detailOf(job).job!.status).text }}
                </Badge>
                <Badge v-else variant="neutral">模拟规则预检</Badge>
              </span>

              <span class="text-xs break-all text-muted-foreground">
                规则 {{ job.rule_id }}（版本 {{ job.rule_version }}）· 实例 #{{ job.instance_id }} · 线路 {{ job.line_id }}
              </span>

              <span v-if="detailOf(job).phase === 'loading'" class="text-xs text-muted-foreground" data-state="detail-loading">
                正在读取任务详情…
              </span>
              <span v-else-if="detailOf(job).phase === 'mismatch'" class="text-xs text-warning" data-state="detail-mismatch">
                任务详情与待办不一致（任务、线路或规则版本不符），已按无法核对处理。
              </span>
              <span v-else-if="detailOf(job).phase === 'error'" class="text-xs text-muted-foreground" data-state="detail-error">
                暂时读不到任务详情；仍可按任务 ID 直达试测队列核对。
              </span>
              <span v-else class="text-xs text-muted-foreground" data-state="detail-deferred">
                点此按任务 ID 直达试测队列并展开。
              </span>
            </button>
          </li>
        </ul>
        <p class="text-xs leading-relaxed text-muted-foreground">
          “可复核”只代表可以打开复核，不代表同意接入或线上健康；复核与批准在“渠道入库”页以正式审批为准。
        </p>
      </template>
    </template>

    <Button variant="outline" size="sm" data-testid="ops-open-intake" @click="emit('openIntake')">前往“渠道入库”</Button>
  </section>
</template>
