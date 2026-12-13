<script setup lang="ts">
// 流量历史只读页面（GitHub #18 / Orca 153）。
//
// 独立只读页面：以“流量历史”注册在 AppPage 导航中，与财务核对分开。
// - 目标只来自服务端返回的已授权登记；历史只在显式选择后读取。
// - 第一页摘要单独展示；续页只追加较早记录，摘要不随翻页改变。
// - 没有自动轮询、预取或自动翻页；离开页面（KeepAlive 停用）会中止读取。
// - 只读：没有写控件，也不从 AggregateOnly / complete=false 的证据里得出健康、
//   排行、财务或保护结论。

import { computed } from 'vue'
import { ArrowLeft, History, LoaderCircle, RefreshCw, ShieldAlert, TriangleAlert } from '@lucide/vue'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { HelpTip } from '@/components/ui/help'
import { useTrafficHistory } from '@/composables/useTrafficHistory'
import TrafficObservationRow from './TrafficObservationRow.vue'
import TrafficStateBadge from './TrafficStateBadge.vue'
import TrafficTargetPicker from './TrafficTargetPicker.vue'
import TrafficMetricGrid from './TrafficMetricGrid.vue'
import {
  describeTrafficError,
  formatCount,
  formatMoment,
  formatWindow,
  isRejectedTrafficError,
  isRetryableTrafficError,
} from './format'

const traffic = useTrafficHistory()
const { targets, history, pausedNotice, sessionNotice } = traffic

const historyCopy = computed(() => describeTrafficError(history.value.error))
const historyRetryable = computed(() => isRetryableTrafficError(history.value.error))
// 后端拒绝续页位置：同一游标重试没有意义，只能从该目标的第一页重新读取。
const historyRejected = computed(() => isRejectedTrafficError(history.value.error))
const historyDenied = computed(() => {
  const error = history.value.error
  return (
    typeof error === 'object' &&
    error !== null &&
    'kind' in error &&
    (error.kind === 'forbidden' || error.kind === 'conflict')
  )
})
const isScopeChange = computed(
  () =>
    typeof history.value.error === 'object' &&
    history.value.error !== null &&
    'kind' in history.value.error &&
    history.value.error.kind === 'conflict',
)
const moreCopy = computed(() => describeTrafficError(history.value.moreError))

const summary = computed(() => history.value.summary)
// Never sum overlapping buckets or interpret a history cursor as an event watermark.
const observedThrough = computed(() => {
  let end = 0
  for (const row of history.value.items) {
    const m = row.metadata
    if (row.state !== 'Observed' || !row.metrics || row.late || row.conflicting || row.reasons.length || m.partial
      || !m.reliable_from_ts || m.reliable_from_ts > row.window.start || !m.data_start_ts || m.data_start_ts > row.window.start
      || m.last_flushed_at < row.window.end || m.data_end_ts < row.window.end || m.runtime_pending_batch_count
      || m.dropped_failure_event_count || m.dropped_metric_event_count || m.dimension_hash_collision_count
      || m.dimension_overflow_count || m.invalid_sample_count || m.uncovered_channel_types.length) continue
    end = Math.max(end, row.window.end)
  }
  return end ? formatMoment(end) : '暂无可核实窗口'
})
const noNewRows = computed(
  () => history.value.phase === 'ready' && !summary.value?.first && history.value.items.length === 0,
)

// 主从布局的“主”：当前目标的标签只从已读取的目标列表里取，拿不到时退回稳定键。
const selectedTarget = computed(
  () => targets.value.items.find((item) => item.target === history.value.target) ?? null,
)
const targetCountHint = computed(() => {
  const count = targets.value.items.length
  const base = `已读取 ${count} 个授权目标`
  return targets.value.next === null ? base : `${base} · 仍有续查位置`
})

function reloadAfterScopeChange() {
  traffic.refreshTargets()
}
</script>

<template>
  <div class="space-y-6">
    <div class="flex flex-wrap items-center gap-2 rounded-lg border bg-card px-4 py-2 text-[11px] text-muted-foreground">
      <History class="size-4 shrink-0" aria-hidden="true" />
      <span>只读取已登记并授权给你的目标；没有采集或写入控件。</span>
      <HelpTip label="证据口径与边界">
        证据固定为
        <strong class="font-medium text-foreground">complete=false · suitability=AggregateOnly</strong>，
        只能说明观察过；不会给出健康、排行、财务或保护结论。续页只在点击时读取，不自动翻页或轮询。
      </HelpTip>
    </div>

    <Alert v-if="pausedNotice" data-state="paused">
      <RefreshCw class="mt-0.5 size-5 shrink-0 text-muted-foreground" aria-hidden="true" />
      <div class="flex w-full flex-wrap items-start justify-between gap-3">
        <AlertDescription>{{ pausedNotice }}</AlertDescription>
        <div class="flex gap-2">
          <Button
            v-if="history.target"
            variant="outline"
            size="sm"
            @click="traffic.reloadHistory()"
          >
            <RefreshCw aria-hidden="true" />
            重新读取当前目标
          </Button>
          <Button variant="ghost" size="sm" @click="traffic.dismissPausedNotice()">
            关闭提示
          </Button>
        </div>
      </div>
    </Alert>

    <Alert v-if="sessionNotice" variant="warning" data-state="session-changed">
      <ShieldAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
      <div class="flex w-full flex-wrap items-start justify-between gap-3">
        <AlertDescription>{{ sessionNotice }}</AlertDescription>
        <div class="flex gap-2">
          <Button variant="outline" size="sm" @click="traffic.refreshTargets()">
            <RefreshCw aria-hidden="true" />
            读取授权目标
          </Button>
          <Button variant="ghost" size="sm" @click="traffic.dismissSessionNotice()">
            关闭提示
          </Button>
        </div>
      </div>
    </Alert>

    <div class="space-y-4">
      <!-- 上方：全宽横向目标选择器；下方主区：所选目标的摘要与历史。选择前不读取任何历史。 -->
      <aside class="traffic-master min-w-0" data-testid="traffic-master" aria-label="流量目标列表">
        <TrafficTargetPicker
          :phase="targets.phase"
          :items="targets.items"
          :next="targets.next"
          :error="targets.error"
          :loading-more="targets.loadingMore"
          :more-error="targets.moreError"
          :selected="history.target"
          @select="traffic.selectTarget"
          @more="traffic.loadMoreTargets()"
          @refresh="traffic.refreshTargets()"
        />
        <p class="mt-2 text-[11px] text-muted-foreground" data-testid="traffic-target-count">
          {{ targetCountHint }}
        </p>
      </aside>

      <section
        aria-labelledby="traffic-history-heading"
        class="min-w-0 space-y-4"
        data-testid="traffic-detail"
      >
        <h2 id="traffic-history-heading" class="text-base font-semibold">下游请求反馈</h2>

        <div
          v-if="history.target"
          class="rounded-lg border bg-card px-4 py-3"
          data-testid="traffic-current"
        >
          <p class="text-sm font-semibold">当前目标</p>
          <dl class="mt-2 grid grid-cols-2 gap-x-4 gap-y-2 sm:grid-cols-4">
            <div class="min-w-0">
              <dt class="text-xs text-muted-foreground">实例</dt>
              <dd class="truncate text-sm font-medium" data-field="target-instance">{{ selectedTarget?.instance.label || '待观测' }}</dd>
            </div>
            <div class="min-w-0">
              <dt class="text-xs text-muted-foreground">分组</dt>
              <dd class="truncate text-sm font-medium" data-field="target-group">{{ selectedTarget?.group || '待观测' }}</dd>
            </div>
            <div class="min-w-0">
              <dt class="text-xs text-muted-foreground">请求模型</dt>
              <dd class="truncate text-sm font-medium" data-field="target-model">{{ selectedTarget?.requested_model || '待观测' }}</dd>
            </div>
            <div class="min-w-0">
              <dt class="text-xs text-muted-foreground">稳定键</dt>
              <dd class="break-all font-mono text-xs" data-field="target-key">{{ history.target }}</dd>
            </div>
          </dl>
        </div>

        <div
          v-if="!history.target"
          class="rounded-lg border border-dashed bg-card px-4 py-3 text-sm text-muted-foreground"
          data-state="no-selection"
        >
          先在上方选择一个已授权目标；选择后才会读取它的历史，摘要与记录显示在这里。
        </div>

        <p
          v-else-if="history.phase === 'loading'"
          class="flex items-center gap-2 text-sm text-muted-foreground"
          role="status"
          data-state="loading"
        >
          <LoaderCircle class="animate-spin" aria-hidden="true" />
          正在读取所选目标的历史…
        </p>

        <Alert v-else-if="history.phase === 'error'" variant="destructive" data-state="history-error">
          <TriangleAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
          <div class="space-y-2">
            <p class="font-medium">{{ historyCopy.title }}</p>
            <AlertDescription>{{ historyCopy.detail }}</AlertDescription>
            <div class="flex flex-wrap gap-2">
              <Button v-if="historyRetryable" variant="outline" size="sm" @click="traffic.reloadHistory()">
                <RefreshCw aria-hidden="true" />
                重试
              </Button>
              <Button
                v-if="historyDenied"
                variant="outline"
                size="sm"
                data-action="restore-scope"
                @click="isScopeChange ? reloadAfterScopeChange() : traffic.refreshTargets()"
              >
                <ArrowLeft aria-hidden="true" />
                重新读取授权目标
              </Button>
              <Button
                v-if="historyRejected"
                variant="outline"
                size="sm"
                data-action="reread-first-page"
                @click="traffic.reloadHistory()"
              >
                <RefreshCw aria-hidden="true" />
                从第一页重新读取
              </Button>
            </div>
          </div>
        </Alert>

        <template v-else-if="history.phase === 'ready' && summary">
          <div class="space-y-3 rounded-lg border bg-card p-4" data-state="summary">
            <div class="flex flex-wrap items-center justify-between gap-2">
              <h3 class="text-sm font-semibold">最近记录 · 渠道尝试汇总</h3>
              <TrafficStateBadge :state="summary.pageState" role="page" />
            </div>
            <dl class="grid grid-cols-2 gap-3 border-y py-3 text-sm sm:grid-cols-4">
              <div><dt class="text-xs text-muted-foreground">业务请求样本</dt><dd>未知</dd></div>
              <div><dt class="text-xs text-muted-foreground">主动试测次数</dt><dd>未知</dd></div>
              <div><dt class="text-xs text-muted-foreground">来源未知 / 未归属</dt><dd>未知 / 未知</dd></div>
              <div><dt class="text-xs text-muted-foreground">逐尝试事件水位</dt><dd>未接入</dd></div>
            </dl>
            <p class="text-xs text-muted-foreground">已读取范围内最近有效聚合窗口截止：{{ observedThrough }}。缺少逐次事件身份和请求来源，无法去重业务请求或拆分试测。聚合窗口未封口，不计入模型稳定性和成本。</p>
            <template v-if="summary.first">
              <p v-if="summary.first.conflicting || summary.first.late || summary.first.metadata.partial || summary.first.reasons.length" class="text-sm text-warning">该窗口存在冲突、迟到或证据缺口，计数仅为来源记录。</p>
              <p class="text-sm">
                首条窗口 {{ formatWindow(summary.first.window.start, summary.first.window.end) }} ·
                记录 ID {{ summary.first.id }} · 尝试 {{ formatCount(summary.first.metrics?.attempts ?? null) }}
              </p>
              <TrafficMetricGrid :metrics="summary.first.metrics" :state="summary.first.state" />
            </template>
            <p v-else-if="noNewRows" class="text-sm text-muted-foreground" data-state="empty-history">
              当前授权范围没有可展示的样本（{{ summary.pageState }}）。这不是零流量，也不是健康证据。
            </p>
          </div>

          <div v-if="history.items.length > 0" class="overflow-hidden rounded-lg border bg-card">
            <TrafficObservationRow
              v-for="item in history.items"
              :key="item.id"
              :item="item"
            />
          </div>

          <div class="flex flex-wrap items-center gap-3">
            <Button
              v-if="history.next"
              variant="outline"
              :disabled="history.loadingMore"
              :aria-busy="history.loadingMore ? 'true' : 'false'"
              data-action="load-more"
              @click="traffic.loadMoreHistory()"
            >
              <LoaderCircle v-if="history.loadingMore" class="animate-spin" aria-hidden="true" />
              {{ history.loadingMore ? '正在读取更早记录…' : '加载更早记录' }}
            </Button>
            <TrafficStateBadge
              v-else-if="history.lastPageState === 'EndOfPage' || history.items.length > 0"
              :state="history.lastPageState === 'EndOfPage' ? 'EndOfPage' : 'Observed'"
              role="page"
            />
            <p v-if="history.next" class="text-xs text-muted-foreground">
              只在点击时继续，不自动翻页或轮询。
            </p>
          </div>

          <Alert v-if="history.moreError" variant="destructive" data-state="more-error">
            <TriangleAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
            <div class="space-y-1">
              <p class="font-medium">{{ moreCopy.title }}</p>
              <AlertDescription>{{ moreCopy.detail }}</AlertDescription>
            </div>
          </Alert>
        </template>
      </section>
    </div>
  </div>
</template>
