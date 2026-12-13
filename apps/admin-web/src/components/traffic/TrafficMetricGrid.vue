<script setup lang="ts">
import { computed } from 'vue'
import type { TrafficMetrics, TrafficState } from '@/api/traffic'
import { formatCount, formatCoverage, formatLatency, metricNote } from './format'

// 指标只描述已观测的原始计数：缺失说“缺失”，明确零量保留 0，
// 质量成功与上游状态样本都同时给出分母，不计算成功率也不给出健康结论。
const props = defineProps<{
  metrics: TrafficMetrics | null
  state: TrafficState
}>()

const note = computed(() => metricNote(props.metrics, props.state))

const rows = computed(() => {
  const metrics = props.metrics
  if (!metrics) return []
  return [
    {
      key: 'attempts',
      label: '渠道尝试',
      value: formatCount(metrics.attempts),
      hint: `质量分母 ${formatCount(metrics.quality_eligible)}`,
    },
    {
      key: 'successes',
      label: '尝试成功 / 失败',
      value: `${formatCount(metrics.successes)} / ${formatCount(metrics.failures)}`,
      hint: `合格尝试 ${formatCount(metrics.attempt_eligible)}`,
    },
    {
      key: 'retries',
      label: '重试次数',
      value: formatCount(metrics.retries),
      hint: '不抵消先前失败',
    },
    {
      key: 'cancelled',
      label: '客户端取消',
      value: formatCount(metrics.cancelled),
      hint: null,
    },
    {
      key: 'quality',
      label: '来源报告的质量成功',
      value: formatCoverage(metrics.quality_successes, metrics.quality_eligible),
      hint: '样本 / 质量分母',
    },
    {
      key: 'upstream',
      label: '上游调用',
      value: formatCount(metrics.upstream_calls),
      hint: null,
    },
    {
      key: 'status',
      label: '上游状态样本',
      value: formatCoverage(metrics.upstream_status_samples, metrics.upstream_calls),
      hint: '样本 / 上游调用',
    },
    {
      key: 'http_errors',
      label: '上游 4xx / 5xx',
      value: `${formatCount(metrics.upstream_4xx)} / ${formatCount(metrics.upstream_5xx)}`,
      hint: null,
    },
    {
      key: 'rate_limit',
      label: '上游 429',
      value: metrics.upstream_status_samples ? formatCount(metrics.upstream_429) : '未知',
      hint: `状态样本 ${formatCount(metrics.upstream_status_samples)}`,
    },
    {
      key: 'latency',
      label: '平均延迟',
      value: formatLatency(metrics.avg_latency_ms, metrics.latency_samples),
      hint: `样本 ${formatCount(metrics.latency_samples)}`,
    },
    {
      key: 'p95_latency',
      label: 'P95 延迟',
      value:
        metrics.p95_latency_ms === null
          ? '缺失'
          : formatLatency(metrics.p95_latency_ms, metrics.latency_samples),
      hint: null,
    },
    {
      key: 'ttft',
      label: '平均 TTFT',
      value: formatLatency(metrics.avg_ttft_ms, metrics.ttft_samples),
      hint: `样本 ${formatCount(metrics.ttft_samples)}`,
    },
    {
      key: 'p95_ttft',
      label: 'P95 TTFT',
      value:
        metrics.p95_ttft_ms === null
          ? '缺失'
          : formatLatency(metrics.p95_ttft_ms, metrics.ttft_samples),
      hint: null,
    },
    {
      key: 'events',
      label: '写入来源',
      value: `live ${formatCount(metrics.live_events)} · legacy ${formatCount(metrics.legacy_events)}`,
      hint: null,
    },
  ]
})
</script>

<template>
  <div class="space-y-3">
    <p v-if="note" class="rounded-md border border-warning/40 bg-warning-soft px-3 py-2 text-foreground" data-metric="missing">
      {{ note }}
    </p>
    <template v-else-if="metrics">
      <dl class="grid grid-cols-2 gap-x-4 gap-y-2 sm:grid-cols-3 lg:grid-cols-4">
        <div v-for="row in rows" :key="row.key" class="min-w-0">
          <dt class="text-xs text-muted-foreground">{{ row.label }}</dt>
          <dd class="truncate text-sm font-medium tabular-nums" :data-metric="row.key">
            {{ row.value }}
          </dd>
          <dd v-if="row.hint" class="truncate text-xs text-muted-foreground">{{ row.hint }}</dd>
        </div>
      </dl>
      <p class="text-xs text-muted-foreground" data-metric="sufficiency">
        样本门槛 至少 {{ formatCount(metrics.minimum_samples) }}；
        {{ metrics.sample_sufficient ? '已达到门槛' : '未达到门槛' }}。
        <template v-if="state === 'NoSamples'">明确零尝试窗口：不是健康证据。</template>
        <template v-else-if="state === 'Stale'">记录已过期：以下保留原数。</template>
      </p>
    </template>
  </div>
</template>
