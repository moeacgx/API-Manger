<script setup lang="ts">
import { computed } from 'vue'
import { Clock3, TriangleAlert } from '@lucide/vue'
import type { TrafficObservation } from '@/api/traffic'
import { Badge } from '@/components/ui/badge'
import TrafficMetricGrid from './TrafficMetricGrid.vue'
import TrafficStateBadge from './TrafficStateBadge.vue'
import { formatCount, formatMoment, formatReason, formatWindow } from './format'

// 一行是一条已经保存的观测窗口。迟到、冲突与来源缺证各自独立显示，
// Observed 不会覆盖这些警告；完整性与适用性原样标注为证据边界。
const props = defineProps<{ item: TrafficObservation }>()

const reasons = computed(() => props.item.reasons.map((reason) => formatReason(reason)))

const sourceLabel = computed(
  () => `${props.item.source} · ${props.item.source_commit} · ${props.item.requested_source}`,
)
</script>

<template>
  <article class="space-y-3 border-t px-4 py-4 first:border-t-0" :data-observation="item.id">
    <header class="flex flex-wrap items-start justify-between gap-2">
      <div class="min-w-0 space-y-1">
        <div class="flex flex-wrap items-center gap-2">
          <TrafficStateBadge :state="item.state" />
          <Badge v-if="item.late" variant="warning" data-flag="late">
            <Clock3 aria-hidden="true" />
            迟到写入
          </Badge>
          <Badge v-if="item.conflicting" variant="warning" data-flag="conflicting">
            <TriangleAlert aria-hidden="true" />
            冲突观测
          </Badge>
        </div>
        <p class="text-sm font-medium" data-field="window">{{ formatWindow(item.window.start, item.window.end) }}</p>
        <p class="text-xs text-muted-foreground" data-field="received">
          接收于 {{ formatMoment(item.received_at) }} · 归属代数 {{ item.generation }}
        </p>
      </div>
      <p class="text-xs text-muted-foreground" data-field="source">来源 {{ sourceLabel }}</p>
    </header>

    <TrafficMetricGrid :metrics="item.metrics" :state="item.state" />
    <dl class="grid gap-2 border-t pt-3 text-xs tabular-nums sm:grid-cols-3">
      <div><dt class="text-muted-foreground">来源数据截止</dt><dd>{{ item.metadata.data_end_ts ? formatMoment(item.metadata.data_end_ts) : '未知' }}</dd></div>
      <div><dt class="text-muted-foreground">最近刷盘</dt><dd>{{ item.metadata.last_flushed_at ? formatMoment(item.metadata.last_flushed_at) : '未知' }}</dd></div>
      <div><dt class="text-muted-foreground">待刷批次 / 刷盘失败</dt><dd>{{ formatCount(item.metadata.runtime_pending_batch_count) }} / {{ formatCount(item.metadata.runtime_flush_failure_count) }}</dd></div>
      <div><dt class="text-muted-foreground">丢失指标 / 失败事件</dt><dd>{{ formatCount(item.metadata.dropped_metric_event_count) }} / {{ formatCount(item.metadata.dropped_failure_event_count) }}</dd></div>
      <div><dt class="text-muted-foreground">无效样本 / 维度溢出</dt><dd>{{ formatCount(item.metadata.invalid_sample_count) }} / {{ formatCount(item.metadata.dimension_overflow_count) }}</dd></div>
      <div><dt class="text-muted-foreground">覆盖状态</dt><dd>{{ item.metadata.partial || item.metadata.data_end_ts < item.window.end || item.metadata.last_flushed_at < item.window.end ? '覆盖有缺口' : '未证明封口' }}</dd></div>
    </dl>

    <div v-if="reasons.length > 0" class="flex flex-wrap items-center gap-1.5">
      <span class="text-xs text-muted-foreground">缺证原因</span>
      <Badge v-for="reason in reasons" :key="reason" variant="neutral" data-flag="reason">
        {{ reason }}
      </Badge>
    </div>

    <p v-if="item.metadata.partial" class="text-xs text-muted-foreground" data-field="partial">
      源站报告这一批数据不完整（partial）；缺证原因与计数原样保留。
    </p>
    <p class="text-xs text-muted-foreground" data-field="evidence">
      证据边界：complete=false · suitability=AggregateOnly，只能说明观察过，不能作为健康、排行、财务或保护结论。
    </p>
  </article>
</template>
