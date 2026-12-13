<script setup lang="ts">
import { usePersonal } from '@/composables/usePersonal'
import { computed } from 'vue'
import { ChevronRight, ClipboardCheck, Info, LoaderCircle, ShieldAlert, TriangleAlert } from '@lucide/vue'
import type { DemoAlert, PendingApprovals, PendingJob } from '@/api/operations'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { HelpTip } from '@/components/ui/help'
import type { TodoDetailState } from '@/composables/useOperationsTodos'
import { jobGroupName, jobModelName, jobSiteName, jobStatusCopy } from '@/lib/intake-format'
import { pendingReasonCopy } from './format'

// 待我处理：服务端权威待复核结果与本机演示提醒合成同一个连续清单（同一张卡）。
// - 计数是当前可见条目，不是待办总数；扫描/省略/固定边界只放在帮助入口。
// - 待审短徽标固定为“试测通过待审”；详情未就绪时仍标注“模拟规则预检”。
// - 有详情时用「模型 · 站点 · 分组」，不露规则/实例/线路内部键。
// - 待审行按精确 job_id 直达试测队列；演示提醒只按种类进入已有的财务页或流量页，
//   不载入任意 URL 或动作，也不构造不存在的详情链接。
// - 无范围、无权限与读取失败仍是简短状态，并明确不是“没有待办”。

type TodoState = 'loading' | 'unavailable' | 'ready'
type TodoReason = 'no-scope' | 'load-error' | null

const props = withDefaults(
  defineProps<{
    state: TodoState
    reason: TodoReason
    pending: PendingApprovals | null
    details: Record<string, TodoDetailState>
    /** 仅本机回环演示：最多 3 条合成提醒；正式服务不返回。 */
    alerts?: DemoAlert[]
  }>(),
  { alerts: () => [] },
)
const emit = defineEmits<{
  openIntake: []
  openJob: [id: string]
  navigate: [page: 'finance' | 'traffic' | 'channels']
}>()

const pendingReason = computed(() => (props.pending ? pendingReasonCopy(props.pending.reason) : null))
/** 可复核条数只在权威待复核结果就绪时给出；它不是待办总数。 */
const openable = computed(() =>
  props.pending !== null && props.pending.state === 'ready_to_review' ? props.pending.items.length : null,
)
/** 同一个连续清单里的条目：可复核待办在前，演示提醒在后。 */
const readyItems = computed(() =>
  props.pending !== null && props.pending.state === 'ready_to_review' ? props.pending.items : [],
)
const rowCount = computed(() => readyItems.value.length + props.alerts.length)
const showNoItems = computed(
  () => props.pending?.state === 'ready_to_review' && rowCount.value === 0,
)

/** 待审短徽标；合成性质由页面与帮助说明，不重复写进每一行。 */
const PENDING_BADGE = '试测通过待审'

const ALERT_BADGE: Record<DemoAlert['kind'], string> = {
  cost_unreconciled: '成本未对账',
  capacity: '容量告警',
  suspected_loss: '疑似亏损',
}
const ALERT_TONE: Record<DemoAlert['kind'], 'warning' | 'danger'> = {
  cost_unreconciled: 'warning',
  capacity: 'warning',
  suspected_loss: 'danger',
}
/** 只按种类进入既有独立页：容量 → 流量历史，成本/亏损 → 财务核对。 */
const ALERT_TARGET: Record<DemoAlert['kind'], 'finance' | 'traffic'> = {
  cost_unreconciled: 'finance',
  capacity: 'traffic',
  suspected_loss: 'finance',
}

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
const personal = usePersonal()
</script>

<template>
  <section class="min-w-0 space-y-2.5" aria-labelledby="ops-todo-heading" data-testid="ops-pending">
    <div class="flex flex-wrap items-center justify-between gap-x-3 gap-y-1">
      <h3 id="ops-todo-heading" class="flex flex-wrap items-center gap-2 text-sm font-semibold">
        <ClipboardCheck class="size-4" aria-hidden="true" />
        待我处理
        <span
          v-if="state === 'ready' && pending !== null"
          class="text-xs font-normal text-muted-foreground tabular-nums"
          data-testid="ops-pending-count"
        >
          {{ rowCount }}
        </span>
        <Badge
          v-if="alerts.length > 0"
          variant="warning"
          class="px-1.5 py-0 text-[10px]"
          data-testid="ops-demo-hint"
        >
          演示数据
        </Badge>
        <HelpTip label="待办口径">
          <template v-if="pending">
            <p data-testid="ops-pending-summary">
              本次有界扫描检查了 {{ pending.scanned }} 条候选 · {{ pending.items.length }} 条可复核 ·
              {{ pending.omitted }} 条省略。可复核条数<strong class="font-medium text-foreground">不是待办总数</strong>，
              截断时仍可能有没有检查到的待审批任务。
            </p>
            <p class="mt-1.5">
              待办只包含模拟通过、等待人工确认的入库任务。“可复核”只代表可以打开复核，不代表同意接入或线上健康；
              批准以“渠道入库”页的正式审批为准。
            </p>
          </template>
          <p class="mt-1.5">
            本机演示中的“成本未对账”“容量告警”“疑似亏损”只按种类进入已有的财务核对或流量历史页，
            不携带详情链接，也不改变任何审批或报价资格。
          </p>
          <p v-if="pendingReason" class="mt-1.5" data-state="omitted">{{ pendingReason }}</p>
        </HelpTip>
      </h3>
    </div>

    <!-- 暂不可核对：无授权范围或读取失败。与“真正无待办”明确区分。 -->
    <p v-if="state === 'loading'" role="status" class="flex items-center gap-2 text-sm text-muted-foreground" data-testid="ops-todo-loading">
      <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
      正在核对待办…
    </p>

    <Alert v-else-if="state === 'unavailable'" variant="warning" data-state="unverifiable" data-testid="ops-todo-unverifiable">
      <TriangleAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
      <AlertDescription>
        <template v-if="props.reason === 'no-scope'">
          <template v-if="personal">
            暂无可用的模型范围。添加站点并为线路分类后，才能核对待办。
            <Button variant="outline" size="sm" @click="emit('navigate', 'channels')">
              去添加渠道<ChevronRight aria-hidden="true" />
            </Button>
          </template>
          <template v-else>当前账号没有可用的已授权用途与模型范围，暂不可核对待办。这不等于没有待办。</template>
        </template>
        <template v-else>
          运营数据读取失败，暂不可核对待办。可以稍后重新读取；这不是“没有待办”。
        </template>
      </AlertDescription>
    </Alert>

    <template v-else>
      <Alert v-if="pending?.state === 'forbidden'" variant="warning" data-state="forbidden">
        <ShieldAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
        <AlertDescription>
          当前账号没有审批绑定权限，或没有对应实例的授权，所以这里没有扫描任何任务。
          这不是“没有待办”。
        </AlertDescription>
      </Alert>

      <Alert v-else-if="pending?.state === 'unavailable'" variant="warning" data-state="unavailable">
        <TriangleAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
        <AlertDescription>{{ pendingReason ?? '待复核暂时无法读取。' }}</AlertDescription>
      </Alert>

      <Alert v-if="pending?.state === 'ready_to_review' && pending.truncated" variant="warning" data-state="truncated">
        <Info class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
        <AlertDescription>
          检查数量已达 50 条上限，仍可能有没有检查到的待审批任务。这里不是待办总数，也不能据此认为已经处理完。
        </AlertDescription>
      </Alert>

      <p v-if="showNoItems" class="rounded-md border border-dashed p-3 text-sm text-muted-foreground" data-state="no-items">
        本次核对没有可打开复核的任务，不等于所有渠道都没有待办。
      </p>

      <!-- 真实待审与演示提醒在同一个连续清单、同一张卡里。 -->
      <ul
        v-else-if="rowCount > 0"
        class="divide-y overflow-hidden rounded-lg border"
        aria-label="待我处理"
        data-testid="ops-todo-list"
      >
        <li v-for="job in readyItems" :key="`job-${job.job_id}`">
          <button
            type="button"
            class="group flex w-full min-w-0 items-start gap-3 bg-card px-4 py-2 text-left transition-colors hover:bg-accent/50 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
            :data-job-id="job.job_id"
            @click="emit('openJob', job.job_id)"
          >
            <span class="mt-0.5 shrink-0">
              <Badge
                v-if="detailOf(job).phase === 'ready' && detailOf(job).job"
                :variant="jobStatusCopy(detailOf(job).job!.status).tone"
                data-testid="ops-todo-status"
              >
                {{ PENDING_BADGE }}
              </Badge>
              <Badge v-else variant="neutral">模拟规则预检</Badge>
            </span>

            <span class="min-w-0 flex-1">
              <span class="block text-[13px] font-medium break-words">{{ canOpen(job) }}</span>
              <span class="mt-0.5 block text-[11px] leading-4 text-muted-foreground">
                <template v-if="detailOf(job).phase === 'loading'" data-state="detail-loading">正在读取任务详情…</template>
                <template v-else-if="detailOf(job).phase === 'mismatch'" data-state="detail-mismatch">任务详情与待办不一致，已按无法核对处理。</template>
                <template v-else-if="detailOf(job).phase === 'error'" data-state="detail-error">暂时读不到任务详情；仍可按任务 ID 直达试测队列核对。</template>
                <template v-else>为什么：试测通过，等待你确认</template>
              </span>
            </span>

            <ChevronRight class="mt-1 size-4 shrink-0 text-muted-foreground/50 group-hover:text-foreground" aria-hidden="true" />
          </button>
        </li>

        <li v-for="alert in alerts" :key="`alert-${alert.id}`">
          <button
            type="button"
            class="group flex w-full min-w-0 items-start gap-3 bg-card px-4 py-2 text-left transition-colors hover:bg-accent/50 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
            :data-alert-kind="alert.kind"
            @click="emit('navigate', ALERT_TARGET[alert.kind])"
          >
            <span class="mt-0.5 shrink-0">
              <Badge :variant="ALERT_TONE[alert.kind]">{{ ALERT_BADGE[alert.kind] }}</Badge>
            </span>
            <span class="min-w-0 flex-1">
              <span class="block text-[13px] font-medium break-words">{{ alert.title }}</span>
              <span class="mt-0.5 block text-[11px] leading-4 text-muted-foreground">为什么：{{ alert.reason }}</span>
            </span>
            <ChevronRight class="mt-1 size-4 shrink-0 text-muted-foreground/50 group-hover:text-foreground" aria-hidden="true" />
          </button>
        </li>
      </ul>
    </template>

    <Button variant="ghost" size="sm" data-testid="ops-open-intake" @click="emit('openIntake')">前往“渠道入库”</Button>
  </section>
</template>
