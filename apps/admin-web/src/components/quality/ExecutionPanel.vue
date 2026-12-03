<script setup lang="ts">
import { computed, ref } from 'vue'
import {
  ChevronDown,
  CircleSlash,
  LoaderCircle,
  Play,
  RefreshCw,
  RotateCcw,
  TriangleAlert,
  X,
} from '@lucide/vue'
import type { ArtifactItem, PlanDetail, QualityJob } from '@/api/quality'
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
import type { ArtifactState, EnqueueAttempt, OperationState } from '@/composables/useQuality'
import { formatTimestamp } from '@/lib/catalog-format'
import { describeQualityError, isQualityRetryable } from '@/lib/quality-error'
import {
  describeReason,
  formatBudget,
  formatCnyFromMicros,
  formatInt,
  jobStatusCopy,
} from '@/lib/quality-format'
import { hasLiveJobs } from '@/composables/useQuality'
import JobArtifacts from './JobArtifacts.vue'
import JobDetail from './JobDetail.vue'

// 执行回执：202 只表示已受理。
// 逐线路任务各自一条，绝不因为一条成功就给同组其它模型晋级。

const props = defineProps<{
  plan: PlanDetail | null
  state: OperationState
  attempt: EnqueueAttempt | null
  busy: boolean
  cancelBusyJobId: string | null
  lineNames: Record<string, string>
  artifacts?: Record<string, ArtifactState>
}>()

const emit = defineEmits<{
  execute: []
  replay: []
  'new-execution': []
  refresh: []
  pause: []
  resume: []
  cancel: [job: QualityJob]
  candidate: [jobId: string]
  'load-artifacts': [jobId: string]
  'download-artifact': [jobId: string, item: ArtifactItem]
  'dismiss-attempt': []
}>()

const expandedId = ref<string | null>(null)
const confirmJob = ref<QualityJob | null>(null)
const confirmNew = ref(false)

const operation = computed(() => props.state.operation)
const items = computed(() => operation.value?.items ?? [])
const live = computed(() => (operation.value ? hasLiveJobs(operation.value) : false))

const totals = computed(() =>
  items.value.reduce(
    (sum, job) => ({
      requests: sum.requests + (job.reserved?.requests ?? 0),
      tokens: sum.tokens + (job.reserved?.tokens ?? 0),
      cost: sum.cost + (job.reserved?.cost_micros_cny ?? 0),
    }),
    { requests: 0, tokens: 0, cost: 0 },
  ),
)

const liveCount = computed(
  () => items.value.filter((job) => job.status === 'queued' || job.status === 'running').length,
)

function lineLabel(job: QualityJob): string {
  return props.lineNames[job.line_id] ?? job.snapshot?.binding.request_model ?? job.line_id
}

function roundText(job: QualityJob): string {
  const rounds = props.plan?.spec.rounds
  if (rounds === undefined) return `第 ${job.round} 轮`
  if (job.round > rounds) return `全部 ${rounds} 轮`
  return `第 ${job.round} / ${rounds} 轮`
}

function canCancel(job: QualityJob): boolean {
  return (
    (job.status === 'queued' || job.status === 'running') &&
    props.cancelBusyJobId === null &&
    !props.busy
  )
}

function toggle(jobId: string) {
  expandedId.value = expandedId.value === jobId ? null : jobId
}

function attemptErrorCopy() {
  return describeQualityError(props.attempt?.error)
}

function stateErrorCopy() {
  return describeQualityError(props.state.error)
}

function updatedAt(): string {
  return props.state.updatedAt
    ? formatTimestamp(new Date(props.state.updatedAt).toISOString())
    : '尚未读取'
}

function confirmCancel() {
  const job = confirmJob.value
  if (!job) return
  confirmJob.value = null
  emit('cancel', job)
}

function requestNewExecution() {
  if (props.attempt?.phase === 'unknown') {
    confirmNew.value = true
    return
  }
  emit('new-execution')
}

function confirmNewExecution() {
  confirmNew.value = false
  emit('new-execution')
}
</script>

<template>
  <section aria-labelledby="execution-heading" class="space-y-3 border-t pt-6">
    <div class="flex flex-wrap items-baseline justify-between gap-2">
      <h2 id="execution-heading" class="text-lg font-semibold">执行</h2>
      <p class="text-xs text-muted-foreground">
        正式质量队列 · 与「渠道入库」的 M1 模拟试测分开
      </p>
    </div>
    <p class="text-xs leading-relaxed text-muted-foreground">
      手动执行会登记一次正式执行；<strong class="font-medium text-foreground">202 只表示已受理</strong>，
      逐线路任务与结果要看回执和证据。传输中断或 5xx 不声称未受理：按原操作键重放，不自动换键。
    </p>

    <!-- 回执状态 -->
    <div
      v-if="attempt?.phase === 'sending'"
      role="status"
      class="flex items-center gap-2 rounded-md border bg-card p-3 text-sm text-muted-foreground"
    >
      <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
      正在提交执行…
    </div>

    <Alert v-else-if="attempt?.phase === 'unknown'" variant="warning">
      <TriangleAlert class="mt-0.5 size-5 shrink-0 text-warning" aria-hidden="true" />
      <div class="grid gap-1">
        <AlertTitle>执行回执未确认</AlertTitle>
        <AlertDescription>
          <p>
            请求可能已经被受理。按原操作键重放会返回同一个执行，不会创建第二次；
            换键新建则可能造成重复计费。
          </p>
          <p class="mt-1 font-mono text-xs break-all text-muted-foreground">
            {{ attempt.operationKey }}
          </p>
          <div class="mt-2 flex flex-wrap gap-2">
            <Button size="sm" :disabled="busy" @click="emit('replay')">按原操作键重放</Button>
            <Button size="sm" variant="outline" :disabled="busy" @click="requestNewExecution">
              开始新的执行
            </Button>
            <Button size="sm" variant="ghost" :disabled="busy" @click="emit('dismiss-attempt')">
              稍后处理
            </Button>
          </div>
        </AlertDescription>
      </div>
    </Alert>

    <Alert v-else-if="attempt?.phase === 'rejected'" variant="destructive">
      <X class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
      <div class="grid gap-1">
        <AlertTitle>执行未被受理</AlertTitle>
        <AlertDescription>
          <p>{{ attemptErrorCopy().title }}</p>
          <p class="mt-0.5">{{ attemptErrorCopy().detail }}</p>
          <div v-if="isQualityRetryable(attempt.error)" class="mt-2">
            <Button size="sm" variant="outline" :disabled="busy" @click="emit('dismiss-attempt')">
              收起
            </Button>
          </div>
        </AlertDescription>
      </div>
    </Alert>

    <!-- 还没有回执 -->
    <div
      v-if="!operation"
      class="rounded-lg border border-dashed bg-card p-4"
    >
      <p class="font-medium">本次会话还没有执行回执</p>
      <p class="mt-1 text-sm text-muted-foreground">
        执行回执不落在浏览器里；刷新页面后需要从证据行重新打开对应任务。
      </p>
      <div class="mt-3 flex flex-wrap gap-2">
        <Button size="sm" :disabled="busy || !plan" @click="emit('execute')">
          <Play aria-hidden="true" />
          手动执行
        </Button>
      </div>
    </div>

    <!-- 回执 -->
    <template v-else>
      <div class="flex flex-wrap items-center justify-between gap-2">
        <div class="min-w-0">
          <p class="text-sm font-medium">
            执行 <span class="font-mono text-xs break-all">{{ operation.id }}</span>
          </p>
          <p class="text-xs text-muted-foreground">
            方案 v{{ operation.items[0]?.plan_version ?? plan?.version ?? '—' }} ·
            最近读取 {{ updatedAt() }}
          </p>
        </div>
        <div class="flex flex-wrap items-center gap-2">
          <Badge :variant="live ? 'warning' : 'neutral'">
            <component
              :is="live ? LoaderCircle : CircleSlash"
              :class="live ? 'animate-spin motion-reduce:animate-none' : ''"
              aria-hidden="true"
            />
            {{ live ? `进行中 ${liveCount}` : '已无进行中任务' }}
          </Badge>
          <Button variant="ghost" size="sm" @click="emit('refresh')">
            <RefreshCw aria-hidden="true" />
            刷新
          </Button>
          <Button
            v-if="state.polling"
            variant="ghost"
            size="sm"
            @click="emit('pause')"
          >
            暂停自动刷新
          </Button>
          <Button
            v-else-if="live"
            variant="ghost"
            size="sm"
            @click="emit('resume')"
          >
            恢复自动刷新
          </Button>
          <Button
            v-if="!live"
            variant="outline"
            size="sm"
            :disabled="busy || !plan"
            @click="requestNewExecution"
          >
            <RotateCcw aria-hidden="true" />
            再执行一次
          </Button>
        </div>
      </div>

      <p class="text-xs text-muted-foreground">
        自动刷新只读取浏览器数据，不改变服务端执行；暂停或离开页面都不会停止后台任务。
      </p>
      <p v-if="state.failures > 0" class="text-xs text-warning">
        自动刷新已连续失败 {{ state.failures }} 次
        <template v-if="!state.polling">，已暂停</template>；服务端执行不受影响。
      </p>

      <Alert v-if="state.error" variant="destructive">
        <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
        <div class="grid gap-1">
          <AlertTitle>{{ stateErrorCopy().title }}</AlertTitle>
          <AlertDescription>
            显示的是上次成功读取的回执，可能已经过期。
            <div v-if="isQualityRetryable(state.error)" class="mt-2">
              <Button variant="outline" size="sm" @click="emit('refresh')">重新读取回执</Button>
            </div>
          </AlertDescription>
        </div>
      </Alert>

      <dl
        class="grid grid-cols-2 gap-3 rounded-lg border bg-card p-4 sm:grid-cols-4"
      >
        <div>
          <dt class="text-xs font-medium text-muted-foreground">本次执行预留请求</dt>
          <dd class="mt-1 text-xl font-semibold tabular-nums">
            {{ formatInt(totals.requests) }}
          </dd>
        </div>
        <div>
          <dt class="text-xs font-medium text-muted-foreground">令牌上界</dt>
          <dd class="mt-1 text-xl font-semibold tabular-nums">{{ formatInt(totals.tokens) }}</dd>
        </div>
        <div>
          <dt class="text-xs font-medium text-muted-foreground">费用上界</dt>
          <dd class="mt-1 text-xl font-semibold tabular-nums">
            {{ formatCnyFromMicros(totals.cost) }}
          </dd>
        </div>
        <div>
          <dt class="text-xs font-medium text-muted-foreground">线路</dt>
          <dd class="mt-1 text-xl font-semibold tabular-nums">{{ items.length }}</dd>
          <p class="text-xs text-muted-foreground">单线路独立结论</p>
        </div>
      </dl>

      <div class="overflow-x-auto rounded-lg border bg-card">
        <table data-testid="execution-table" class="hidden w-full min-w-[56rem] border-collapse text-sm md:table">
          <caption class="sr-only">
            逐线路执行回执：状态与原因来自服务端；展开行显示栅栏、预留与冻结快照。
          </caption>
          <thead>
            <tr class="border-b bg-muted/60 text-left text-xs text-muted-foreground">
              <th scope="col" class="w-10 px-2 py-2"><span class="sr-only">展开</span></th>
              <th scope="col" class="px-3 py-2 font-medium">线路</th>
              <th scope="col" class="px-3 py-2 font-medium">状态</th>
              <th scope="col" class="px-3 py-2 font-medium">原因</th>
              <th scope="col" class="px-3 py-2 font-medium">轮次</th>
              <th scope="col" class="px-3 py-2 font-medium">栅栏</th>
              <th scope="col" class="px-3 py-2 font-medium">预留</th>
              <th scope="col" class="px-3 py-2 font-medium">操作</th>
            </tr>
          </thead>
          <tbody>
            <template v-for="job in items" :key="job.id">
              <tr class="border-b align-top last:border-b-0">
                <td class="px-2 py-2">
                  <button
                    type="button"
                    class="grid size-8 place-items-center rounded-md text-muted-foreground hover:bg-accent hover:text-accent-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                    :aria-expanded="expandedId === job.id"
                    :aria-label="`${expandedId === job.id ? '收起' : '展开'} ${lineLabel(job)} 的回执详情`"
                    @click="toggle(job.id)"
                  >
                    <ChevronDown
                      class="size-4 transition-transform motion-reduce:transition-none"
                      :class="expandedId === job.id ? 'rotate-180' : ''"
                      aria-hidden="true"
                    />
                  </button>
                </td>
                <td class="px-3 py-2">
                  <p class="font-medium">{{ lineLabel(job) }}</p>
                  <p class="font-mono text-xs break-all text-muted-foreground">{{ job.line_id }}</p>
                </td>
                <td class="px-3 py-2">
                  <Badge :variant="jobStatusCopy(job.status).tone">
                    <component :is="jobStatusCopy(job.status).icon" aria-hidden="true" />
                    {{ jobStatusCopy(job.status).text }}
                  </Badge>
                </td>
                <td class="px-3 py-2 text-xs">
                  {{ describeReason(job.reason).title }}
                  <span class="block font-mono text-xs text-muted-foreground">{{ job.reason }}</span>
                </td>
                <td class="px-3 py-2 text-xs tabular-nums">{{ roundText(job) }}</td>
                <td class="px-3 py-2 font-mono text-xs tabular-nums">{{ job.fence }}</td>
                <td class="px-3 py-2 text-xs tabular-nums">
                  {{ formatInt(job.reserved.requests) }} 次
                  <span class="block text-muted-foreground">
                    {{ formatCnyFromMicros(job.reserved.cost_micros_cny) }}
                  </span>
                </td>
                <td class="px-3 py-2">
                  <div class="flex flex-wrap gap-1">
                    <Button
                      variant="ghost"
                      size="sm"
                      @click="emit('candidate', job.id)"
                    >
                      候选
                    </Button>
                    <Button
                      variant="ghost"
                      size="sm"
                      :disabled="!canCancel(job)"
                      @click="confirmJob = job"
                    >
                      取消
                    </Button>
                  </div>
                </td>
              </tr>
              <tr v-if="expandedId === job.id" class="border-b bg-muted/20 last:border-b-0">
                <td colspan="8" class="px-3 py-3">
                  <JobDetail
                    :job="job"
                    :rounds="plan?.spec.rounds ?? null"
                    :line-name="lineNames[job.line_id] ?? null"
                  />
                  <JobArtifacts
                    class="mt-3"
                    :job="job"
                    :state="artifacts?.[job.id] ?? null"
                    @load="emit('load-artifacts', $event)"
                    @download="emit('download-artifact', job.id, $event)"
                  />
                </td>
              </tr>
            </template>
          </tbody>
        </table>

        <!-- 约 390px 窄屏：每条线路一张可读的行详情，操作不依赖横向滚动。 -->
        <ul class="divide-y md:hidden" data-testid="execution-list">
          <li v-for="job in items" :key="job.id" class="p-3">
            <div class="flex items-start justify-between gap-2">
              <div class="min-w-0">
                <p class="truncate text-sm font-medium">{{ lineLabel(job) }}</p>
                <p class="font-mono text-xs break-all text-muted-foreground">{{ job.line_id }}</p>
              </div>
              <Badge :variant="jobStatusCopy(job.status).tone" class="shrink-0">
                <component :is="jobStatusCopy(job.status).icon" aria-hidden="true" />
                {{ jobStatusCopy(job.status).text }}
              </Badge>
            </div>
            <p class="mt-1 text-xs">{{ describeReason(job.reason).title }}</p>
            <p class="mt-1 text-xs text-muted-foreground tabular-nums">
              {{ roundText(job) }} · 栅栏 {{ job.fence }} ·
              预留 {{ formatInt(job.reserved.requests) }} 次
            </p>
            <div class="mt-2 flex flex-wrap gap-2">
              <Button
                variant="ghost"
                size="sm"
                :aria-expanded="expandedId === job.id"
                @click="toggle(job.id)"
              >
                {{ expandedId === job.id ? '收起' : '详情' }}
              </Button>
              <Button variant="outline" size="sm" @click="emit('candidate', job.id)">
                候选
              </Button>
              <Button
                variant="ghost"
                size="sm"
                :disabled="!canCancel(job)"
                @click="confirmJob = job"
              >
                取消
              </Button>
            </div>
            <div v-if="expandedId === job.id" class="mt-2 border-t pt-2">
              <JobDetail
                :job="job"
                :rounds="plan?.spec.rounds ?? null"
                :line-name="lineNames[job.line_id] ?? null"
              />
              <JobArtifacts
                class="mt-3"
                :job="job"
                :state="artifacts?.[job.id] ?? null"
                @load="emit('load-artifacts', $event)"
                @download="emit('download-artifact', job.id, $event)"
              />
            </div>
          </li>
        </ul>
      </div>

      <p class="text-xs text-muted-foreground">
        取消只按对上的栅栏生效；已发出的请求不保证退费。预算按保守上界占用，缺失字段不会被补成 0。
      </p>
    </template>

    <!-- 取消确认：不使用原生 confirm。 -->
    <Dialog :open="confirmJob !== null" @update:open="(open) => { if (!open) confirmJob = null }">
      <DialogContent>
        <header class="border-b p-4">
          <DialogTitle>取消这条线路的任务？</DialogTitle>
          <DialogDescription class="mt-1">
            只取消这一条线路，不影响同组其它模型或其它线路。
          </DialogDescription>
        </header>
        <div v-if="confirmJob" class="space-y-3 p-4 text-sm">
          <dl class="grid gap-1">
            <div class="flex justify-between gap-3">
              <dt class="text-muted-foreground">线路</dt>
              <dd class="text-right break-all">{{ lineLabel(confirmJob) }}</dd>
            </div>
            <div class="flex justify-between gap-3">
              <dt class="text-muted-foreground">状态</dt>
              <dd>{{ jobStatusCopy(confirmJob.status).text }}</dd>
            </div>
            <div class="flex justify-between gap-3">
              <dt class="text-muted-foreground">栅栏</dt>
              <dd class="font-mono tabular-nums">{{ confirmJob.fence }}</dd>
            </div>
            <div class="flex justify-between gap-3">
              <dt class="text-muted-foreground">已预留</dt>
              <dd class="text-right">{{ formatBudget(confirmJob.reserved) }}</dd>
            </div>
          </dl>
          <Alert variant="warning">
            <TriangleAlert class="mt-0.5 size-5 shrink-0 text-warning" aria-hidden="true" />
            <AlertDescription>
              已发出的请求不会自动退费。取消后旧领取失效，但结果仍可能变为未知；
              停止自动刷新只停止浏览器读取。
            </AlertDescription>
          </Alert>
        </div>
        <footer class="flex justify-end gap-2 border-t p-4">
          <DialogClose as-child>
            <Button variant="ghost">返回</Button>
          </DialogClose>
          <Button @click="confirmCancel">确认取消</Button>
        </footer>
      </DialogContent>
    </Dialog>

    <!-- 未确认回执后新建执行：明确二次确认，避免重复计费。 -->
    <Dialog :open="confirmNew" @update:open="(open) => { if (!open) confirmNew = false }">
      <DialogContent>
        <header class="border-b p-4">
          <DialogTitle>仍然新建执行？</DialogTitle>
          <DialogDescription class="mt-1">
            原操作键的结果未确认。新建执行会使用新的操作键，可能造成第二次计费。
          </DialogDescription>
        </header>
        <div class="p-4">
          <Alert variant="warning">
            <TriangleAlert class="mt-0.5 size-5 shrink-0 text-warning" aria-hidden="true" />
            <AlertDescription>
              只有在确认原执行没有被受理时才这样做。能重放时优先按原操作键重放。
            </AlertDescription>
          </Alert>
        </div>
        <footer class="flex justify-end gap-2 border-t p-4">
          <DialogClose as-child>
            <Button variant="ghost">返回</Button>
          </DialogClose>
          <Button @click="confirmNewExecution">仍然新建</Button>
        </footer>
      </DialogContent>
    </Dialog>
  </section>
</template>
