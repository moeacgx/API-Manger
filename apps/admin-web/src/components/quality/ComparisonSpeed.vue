<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import type { ComparisonChannel } from '@/api/quality-comparison'
import { formatInt, formatMs } from '@/lib/quality-format'
import {
  bucketKey,
  bucketLabel,
  compareBuckets,
  formatTokensPerSecond,
  isTextMode,
  rateValue,
  type OutputSpeedBucket,
  type SpeedMoment,
  type SpeedRate,
} from '@/lib/quality-speed'

// 渠道测速对比：只读服务端按完整授权范围聚合的 channels[].summary.output_speed，
// 与逐轮明细分页无关（翻页不改变这里的任何数字）。
// - 一次只比较一个 (mode, output_token_source) 桶，不混流式、非流式与计数来源。

const props = defineProps<{
  channels: ComparisonChannel[]
  selectedChannelId: string | null
  unknownSelected: boolean
}>()

const emit = defineEmits<{
  'select-channel': [id: string]
  'select-unknown': []
}>()

interface ChannelBucket {
  id: string | null
  name: string
  bucket: OutputSpeedBucket
}

function channelName(channel: ComparisonChannel): string {
  if (channel.channel_id === null) return '未知归属'
  return channel.channel_name ?? channel.channel_id
}

const anySpeed = computed(() => props.channels.some((channel) => channel.summary.output_speed))

const bucketOptions = computed(() => {
  const map = new Map<string, OutputSpeedBucket>()
  for (const channel of props.channels) {
    for (const bucket of channel.summary.output_speed?.buckets ?? []) {
      if (!map.has(bucketKey(bucket))) map.set(bucketKey(bucket), bucket)
    }
  }
  return [...map.entries()]
    .sort(([, a], [, b]) => compareBuckets(a, b))
    .map(([key, bucket]) => ({ key, label: bucketLabel(bucket), bucket }))
})

const chosen = ref<string | null>(null)
watch(
  bucketOptions,
  (options) => {
    if (!options.some((option) => option.key === chosen.value)) chosen.value = options[0]?.key ?? null
  },
  { immediate: true },
)

const current = computed(() => bucketOptions.value.find((option) => option.key === chosen.value)?.bucket ?? null)

const rows = computed<ChannelBucket[]>(() => {
  if (!chosen.value) return []
  const list: ChannelBucket[] = []
  for (const channel of props.channels) {
    const bucket = channel.summary.output_speed?.buckets.find((entry) => bucketKey(entry) === chosen.value)
    if (bucket) list.push({ id: channel.channel_id, name: channelName(channel), bucket })
  }
  return list
})

const minimumRankedSamples = 2

function canRank(rate: SpeedRate): boolean {
  return rate.samples >= minimumRankedSamples && rate.duration_ms > 0
}

const ranked = computed(() =>
  rows.value
    .filter((row) => canRank(row.bucket.request))
    .sort((a, b) => {
      const aRate = a.bucket.request
      const bRate = b.bucket.request
      const left = BigInt(aRate.tokens) * BigInt(bRate.duration_ms)
      const right = BigInt(bRate.tokens) * BigInt(aRate.duration_ms)
      if (left !== right) return left > right ? -1 : 1
      return (a.id ?? '').localeCompare(b.id ?? '')
    }),
)
const unranked = computed(() => rows.value.filter((row) => !canRank(row.bucket.request)))
const absent = computed(() => {
  const present = new Set(rows.value.map((row) => row.id))
  return props.channels.filter((channel) => !present.has(channel.channel_id)).map(channelName)
})

function rateText(rate: SpeedRate): { value: string; detail: string } {
  const value = rateValue(rate)
  return value === null
    ? { value: '未测得', detail: '' }
    : {
        value: formatTokensPerSecond(value),
        detail: `${formatInt(rate.samples)} 个 · ${formatInt(rate.tokens)} token / ${formatMs(rate.duration_ms)}`,
      }
}

function momentText(moment: SpeedMoment): { value: string; detail: string } {
  return moment.p95_ms === null
    ? { value: '未测得', detail: '' }
    : { value: formatMs(moment.p95_ms), detail: `P95 · ${formatInt(moment.samples)} 个` }
}

interface Column {
  key: string
  label: string
  read: (bucket: OutputSpeedBucket) => { value: string; detail: string }
}

const columns = computed<Column[]>(() => {
  const bucket = current.value
  if (!bucket) return []
  const list: Column[] = []
  const hasUsage = bucket.output_token_source !== null
  if (hasUsage) list.push({ key: 'request', label: '整次平均', read: (b) => rateText(b.request) })
  if (bucket.mode === 'text_stream') {
    if (hasUsage) list.push({ key: 'post_first', label: '首字后速度', read: (b) => rateText(b.post_first) })
    list.push({ key: 'first_text', label: '首字等待', read: (b) => momentText(b.first_text) })
  }
  if (bucket.mode === 'image_stream') {
    list.push({ key: 'first_preview', label: '首张预览', read: (b) => momentText(b.first_preview) })
  }
  if (!isTextMode(bucket.mode)) {
    list.push({ key: 'final_image', label: '最终成图', read: (b) => momentText(b.final_image) })
  }
  return list
})

function isSelected(row: ChannelBucket): boolean {
  return row.id === null ? props.unknownSelected : row.id === props.selectedChannelId
}

function select(row: ChannelBucket) {
  if (row.id === null) emit('select-unknown')
  else emit('select-channel', row.id)
}
</script>

<template>
  <section class="space-y-2" aria-labelledby="comparison-speed-heading" data-testid="comparison-speed">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <h4 id="comparison-speed-heading" class="text-xs font-semibold">输出测速</h4>
      <div
        v-if="bucketOptions.length > 1"
        role="group"
        aria-label="测速口径"
        class="flex flex-wrap gap-1 rounded-lg bg-muted p-1"
        data-testid="speed-bucket-switch"
      >
        <button
          v-for="option in bucketOptions"
          :key="option.key"
          type="button"
          class="min-h-8 rounded-md border px-2.5 text-xs transition-colors focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-ring motion-reduce:transition-none"
          :class="
            chosen === option.key
              ? 'border-border bg-card font-semibold text-foreground'
              : 'border-transparent text-muted-foreground hover:text-foreground'
          "
          :aria-pressed="chosen === option.key"
          :data-bucket="option.key"
          @click="chosen = option.key"
        >
          {{ option.label }}
        </button>
      </div>
    </div>

    <p v-if="!anySpeed" class="text-[11px] text-muted-foreground" data-testid="comparison-speed-absent">
      所选范围没有测速汇总：未测得（旧记录或服务端未提供），不是 0。
    </p>
    <p v-else-if="bucketOptions.length === 0" class="text-[11px] text-muted-foreground" data-testid="comparison-speed-empty">
      所选范围没有可用的测速样本。
    </p>

    <template v-else-if="current">
      <p v-if="bucketOptions.length === 1" class="text-[11px] text-muted-foreground">
        口径：{{ bucketOptions[0]!.label }}
      </p>
      <div class="overflow-x-auto rounded-md border">
        <table class="w-full min-w-[36rem] border-collapse text-xs" data-testid="speed-table">
          <thead>
            <tr class="bg-muted/60 text-left text-muted-foreground">
              <th scope="col" class="px-2 py-1.5 font-medium">渠道</th>
              <th v-for="column in columns" :key="column.key" scope="col" class="px-2 py-1.5 font-medium">
                {{ column.label }}
              </th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="(row, index) in ranked"
              :key="`ranked-${row.id ?? 'unknown'}`"
              class="border-t"
              :class="isSelected(row) ? 'bg-primary/5' : ''"
              data-testid="speed-row"
              :data-channel="row.id ?? 'unknown'"
            >
              <th scope="row" class="px-2 py-1.5 text-left font-normal">
                <button
                  type="button"
                  class="min-h-8 rounded text-left font-medium hover:underline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                  :aria-pressed="isSelected(row)"
                  @click="select(row)"
                >
                  <span class="tabular-nums text-muted-foreground">{{ index + 1 }}.</span> {{ row.name }}
                </button>
              </th>
              <td v-for="column in columns" :key="column.key" class="px-2 py-1.5 tabular-nums" :data-speed="column.key">
                <span class="block">{{ column.read(row.bucket).value }}</span>
                <span v-if="column.read(row.bucket).detail" class="block text-muted-foreground">
                  {{ column.read(row.bucket).detail }}
                </span>
              </td>
            </tr>
            <tr
              v-for="row in unranked"
              :key="`unranked-${row.id ?? 'unknown'}`"
              class="border-t text-muted-foreground"
              data-testid="speed-row-unranked"
              :data-channel="row.id ?? 'unknown'"
            >
              <th scope="row" class="px-2 py-1.5 text-left font-normal">
                <button
                  type="button"
                  class="min-h-8 rounded text-left hover:underline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                  :aria-pressed="isSelected(row)"
                  @click="select(row)"
                >
                  {{ row.name }}（{{ rateValue(row.bucket.request) === null ? '未进入排序' : '样本少' }}）
                </button>
              </th>
              <td v-for="column in columns" :key="column.key" class="px-2 py-1.5 tabular-nums" :data-speed="column.key">
                <span class="block">{{ column.read(row.bucket).value }}</span>
                <span v-if="column.read(row.bucket).detail" class="block">{{ column.read(row.bucket).detail }}</span>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <p class="text-[11px] text-muted-foreground">
        按全范围汇总：速度 = 总输出 token ÷ 对应总时长（加权），时刻取最近秩 P95。整次平均至少有 2 个有效样本才参与排名。
        <template v-if="current.output_token_source === null">该口径没有输出用量，不计算速度，也不排序。</template>
      </p>
      <p v-if="absent.length > 0" class="text-[11px] text-muted-foreground" data-testid="speed-absent-channels">
        此口径下未测得：{{ absent.join('、') }}。
      </p>
    </template>
  </section>
</template>
