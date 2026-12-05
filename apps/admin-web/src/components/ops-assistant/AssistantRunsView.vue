<script setup lang="ts">
import { computed, onActivated, onDeactivated, ref } from 'vue'
import { ChevronDown, LoaderCircle, RefreshCw, ShieldAlert, TriangleAlert } from '@lucide/vue'
import type { OpsAgentApi } from '@/api/ops-agent'
import { OpsAgentApiError } from '@/api/ops-agent-contract'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { useAgentRuns } from '@/composables/useAgentRuns'
import {
  BINDING_COPY,
  RUN_EVENT_LABEL,
  RUN_FILTERS,
  RUN_FILTER_LABEL,
  describeAgentError,
  formatInstant,
  jobMatchCopy,
  runHeadline,
  runMatchesFilter,
  runTone,
  type RunFilter,
} from './agent-format'

// 运行历史：只读取打开页签时服务端返回的最近记录；按真实事件与队列状态在前端过滤。
// 展开详情只显示该 run 的任务、审批、期限和事件，不把展开或查看当成执行。

const props = withDefaults(defineProps<{ api?: OpsAgentApi }>(), {})

const { runs, load, refresh, reset } = useAgentRuns({ api: props.api })
const filter = ref<RunFilter>('all')
const expanded = ref<string | null>(null)

const filtered = computed(() => runs.value.items.filter((run) => runMatchesFilter(run, filter.value)))
const errorCopy = computed(() => describeAgentError(runs.value.error))
const forbidden = computed(
  () => runs.value.error instanceof OpsAgentApiError && runs.value.error.kind === 'forbidden',
)

function toggle(runId: string) {
  expanded.value = expanded.value === runId ? null : runId
}

let deactivatedOnce = false
onDeactivated(() => {
  deactivatedOnce = true
  expanded.value = null
  reset()
})
onActivated(() => {
  if (!deactivatedOnce) return
  deactivatedOnce = false
  void load()
})
</script>

<template>
  <section class="min-w-0 space-y-3" aria-labelledby="agent-runs-heading" data-testid="agent-runs">
    <div class="flex flex-wrap items-start justify-between gap-2">
      <div>
        <h2 id="agent-runs-heading" class="text-sm font-semibold">运行历史</h2>
        <p class="text-xs text-muted-foreground">只显示当前实例可读的最近记录；展开查看同一 run 的证据与阶段。</p>
      </div>
      <Button variant="outline" size="sm" :disabled="runs.phase === 'loading'" @click="refresh()">
        <RefreshCw :class="runs.phase === 'loading' ? 'animate-spin motion-reduce:animate-none' : ''" aria-hidden="true" />
        刷新
      </Button>
    </div>
    <details class="text-[11px] text-muted-foreground">
      <summary class="cursor-pointer hover:text-foreground">历史记录怎么读？</summary>
      <p class="mt-1 leading-5">
        标签是匹配依据，不代表重写了标签；分组是目标提案，不代表已提前分配；
        “已批准 · 待模拟绑定”只表示本次审批创建了模拟队列任务，执行进展另见绑定状态。
      </p>
    </details>

    <div class="flex flex-wrap gap-1.5" role="group" aria-label="运行历史过滤">
      <button
        v-for="item in RUN_FILTERS"
        :key="item"
        type="button"
        class="rounded-full border px-3 py-1 text-[11px] transition-colors focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
        :class="filter === item ? 'border-primary bg-accent text-accent-foreground' : 'text-muted-foreground hover:text-foreground'"
        :aria-pressed="filter === item ? 'true' : 'false'"
        :data-filter="item"
        @click="filter = item"
      >{{ RUN_FILTER_LABEL[item] }}</button>
    </div>

    <p v-if="runs.phase === 'loading'" role="status" class="flex items-center gap-2 text-sm text-muted-foreground" data-testid="agent-runs-loading">
      <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
      正在读取运行历史…
    </p>

    <Alert v-else-if="runs.phase === 'error'" :variant="forbidden ? 'destructive' : 'warning'" data-testid="agent-runs-error">
      <ShieldAlert v-if="forbidden" class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
      <TriangleAlert v-else class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
      <div class="grid min-w-0 gap-1">
        <AlertTitle>{{ errorCopy.title }}</AlertTitle>
        <AlertDescription>{{ errorCopy.detail }}</AlertDescription>
        <div v-if="!forbidden && errorCopy.retryable" class="mt-2">
          <Button variant="outline" size="sm" @click="load()">重试</Button>
        </div>
      </div>
    </Alert>

    <template v-else>
      <p class="text-xs text-muted-foreground" data-testid="agent-runs-count">
        已读取 {{ runs.items.length }} 条{{ runs.truncated ? '（服务端还有更早记录未返回）' : '' }}
      </p>
      <p v-if="filtered.length === 0" class="rounded-md border border-dashed p-4 text-sm text-muted-foreground" data-testid="agent-runs-empty">
        {{ runs.items.length === 0 ? '当前没有可读的运行记录；这不代表没有历史。' : '当前筛选下没有匹配的运行记录。' }}
      </p>
      <ol v-else class="space-y-2" aria-label="运行记录（最近在上）">
        <li v-for="run in filtered" :key="run.id" class="min-w-0 rounded-lg border bg-card">
          <button
            type="button"
            class="flex min-h-11 w-full min-w-0 items-start gap-3 px-3 py-2.5 text-left transition-colors hover:bg-accent focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
            :aria-expanded="expanded === run.id ? 'true' : 'false'"
            :data-run="run.id"
            data-testid="agent-run-row"
            @click="toggle(run.id)"
          >
            <span class="min-w-0 flex-1 space-y-1">
              <span class="flex flex-wrap items-center gap-2">
                <Badge :variant="runTone(run)">{{ runHeadline(run) }}</Badge>
                <span class="text-xs text-muted-foreground">
                  <time :datetime="run.createdAt">{{ formatInstant(run.createdAt) }}</time>
                </span>
              </span>
              <span class="block truncate text-sm font-medium">{{ run.job.modelKey }}</span>
              <span class="block truncate text-xs text-muted-foreground">
                {{ run.job.ruleId }} · v{{ run.job.ruleVersion }} → {{ run.job.targetInstance }} / {{ run.job.targetGroup }}
              </span>
            </span>
            <ChevronDown
              class="mt-1 size-4 shrink-0 text-muted-foreground transition-transform"
              :class="expanded === run.id ? 'rotate-180' : ''"
              aria-hidden="true"
            />
          </button>

          <div v-if="expanded === run.id" class="space-y-3 border-t px-3 py-3 text-xs" data-testid="agent-run-detail">
            <dl class="grid gap-1.5 sm:grid-cols-[6.5rem_minmax(0,1fr)]">
              <dt class="text-muted-foreground">运行</dt>
              <dd class="break-all">{{ run.id }} · r{{ run.revision }}</dd>
              <dt class="text-muted-foreground">状态</dt>
              <dd>{{ runHeadline(run) }}</dd>
              <dt class="text-muted-foreground">对象</dt>
              <dd class="break-all">{{ run.job.modelKey }} · {{ run.job.lineId }} · 实例 {{ run.job.instanceId }}</dd>
              <dt class="text-muted-foreground">目标</dt>
              <dd class="break-all">{{ run.job.targetInstance }} / {{ run.job.targetGroup }}</dd>
              <dt class="text-muted-foreground">确认标签</dt>
              <dd class="flex flex-wrap gap-1">
                <span v-if="run.job.confirmedTags.length === 0" class="text-muted-foreground">未报告</span>
                <span v-for="tag in run.job.confirmedTags" :key="tag" class="rounded border bg-muted px-1.5 py-0.5">{{ tag }}</span>
              </dd>
              <dt class="text-muted-foreground">审批</dt>
              <dd>{{ run.approvalVersion === null ? '未绑定审批版本' : `原审批版本 v${run.approvalVersion}` }}</dd>
              <dt class="text-muted-foreground">期限</dt>
              <dd>
                创建 <time :datetime="run.createdAt">{{ formatInstant(run.createdAt) }}</time>
                · 预览到期 <time :datetime="run.expiresAt">{{ formatInstant(run.expiresAt) }}</time>
              </dd>
              <dt class="text-muted-foreground">队列结果</dt>
              <dd data-testid="agent-run-binding">
                <template v-if="run.bindingStatus">{{ BINDING_COPY[run.bindingStatus].label }}：{{ BINDING_COPY[run.bindingStatus].detail }}</template>
                <template v-else>尚无模拟绑定队列结果。</template>
              </dd>
            </dl>

            <p class="rounded-md border bg-muted/40 p-2 leading-5 text-muted-foreground">{{ jobMatchCopy(run.job) }}</p>

            <div v-if="run.events.length > 0">
              <p class="mb-1 font-medium">事件</p>
              <ol class="space-y-1 text-muted-foreground">
                <li v-for="event in run.events" :key="event.kind + event.at" data-testid="agent-run-event">
                  {{ RUN_EVENT_LABEL[event.kind] }} · <time :datetime="event.at">{{ formatInstant(event.at) }}</time>
                </li>
              </ol>
            </div>
            <p v-else class="text-muted-foreground">这条运行没有报告历史事件；执行进展只看队列结果，不补造事件。</p>
          </div>
        </li>
      </ol>
    </template>
  </section>
</template>
