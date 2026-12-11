<script setup lang="ts">
import { computed } from 'vue'
import { formatInt, formatMs } from '@/lib/quality-format'
import {
  bucketKey,
  bucketLabel,
  excludedTotal,
  formatTokensPerSecond,
  isTextMode,
  rateValue,
  SPEED_EXCLUSION_LABELS,
  SPEED_EXCLUSIONS,
  type OutputSpeed,
  type OutputSpeedBucket,
  type SpeedMoment,
  type SpeedRate,
} from '@/lib/quality-speed'

// 输出测速摘要：逐轮（本轮全部样本）与渠道比较（服务端全范围聚合）共用。
// 只展示有证据的维度；有效样本为 0 显示“未测得”，不显示 0，也不参与比较。

const props = defineProps<{
  /** undefined = 旧响应没有测速字段；null = 服务端明确未测。 */
  speed: OutputSpeed | null | undefined
  /** 加权口径的说明对象，例如“本轮”或“全范围”。 */
  scopeLabel: string
}>()

interface Cell {
  key: string
  label: string
  value: string
  detail: string
  measured: boolean
}

function rateCell(key: string, label: string, rate: SpeedRate): Cell {
  const value = rateValue(rate)
  return value === null
    ? { key, label, value: '未测得', detail: '没有有效样本', measured: false }
    : {
        key,
        label,
        value: formatTokensPerSecond(value),
        detail: `${formatInt(rate.samples)} 个样本 · ${formatInt(rate.tokens)} token / ${formatMs(rate.duration_ms)}`,
        measured: true,
      }
}

function momentCell(key: string, label: string, moment: SpeedMoment): Cell {
  return moment.p95_ms === null
    ? { key, label, value: '未测得', detail: '没有有效样本', measured: false }
    : {
        key,
        label,
        value: formatMs(moment.p95_ms),
        detail: `P95 · ${formatInt(moment.samples)} 个样本`,
        measured: true,
      }
}

function cells(bucket: OutputSpeedBucket): Cell[] {
  const list: Cell[] = []
  const hasUsage = bucket.output_token_source !== null
  // 原生图片只有明确返回输出 token 才展示整次平均。
  if (hasUsage) list.push(rateCell('request', '整次平均', bucket.request))
  if (bucket.mode === 'text_stream') {
    if (hasUsage) list.push(rateCell('post_first', '首字后速度', bucket.post_first))
    list.push(momentCell('first_text', '首字等待', bucket.first_text))
  }
  if (bucket.mode === 'image_stream') list.push(momentCell('first_preview', '首张预览', bucket.first_preview))
  if (!isTextMode(bucket.mode)) list.push(momentCell('final_image', '最终成图', bucket.final_image))
  return list
}

const buckets = computed(() =>
  (props.speed?.buckets ?? []).map((bucket) => ({
    key: bucketKey(bucket),
    label: bucketLabel(bucket),
    cells: cells(bucket),
  })),
)

const excluded = computed(() => {
  const speed = props.speed
  if (!speed) return []
  return SPEED_EXCLUSIONS.filter((key) => speed.excluded[key] > 0).map((key) => ({
    key,
    text: `${SPEED_EXCLUSION_LABELS[key]} ${formatInt(speed.excluded[key])}`,
  }))
})

const excludedCount = computed(() => (props.speed ? excludedTotal(props.speed.excluded) : 0))
</script>

<template>
  <section class="space-y-2" data-testid="output-speed">
    <p v-if="speed === undefined || speed === null" class="text-xs text-muted-foreground" data-testid="output-speed-absent">
      输出测速：未测得
    </p>
    <template v-else>
      <p v-if="buckets.length === 0" class="text-xs text-muted-foreground" data-testid="output-speed-empty">
        输出测速：没有可用的测速样本
      </p>
      <div
        v-for="bucket in buckets"
        :key="bucket.key"
        class="rounded-md border px-3 py-2"
        data-testid="output-speed-bucket"
        :data-bucket="bucket.key"
      >
        <p class="text-xs font-medium">{{ bucket.label }}</p>
        <dl class="mt-1 grid grid-cols-1 gap-2 text-xs sm:grid-cols-2">
          <div v-for="cell in bucket.cells" :key="cell.key" :data-speed="cell.key">
            <dt class="text-muted-foreground">{{ cell.label }}</dt>
            <dd class="tabular-nums" :class="cell.measured ? 'font-medium' : 'text-muted-foreground'">
              {{ cell.value }}
            </dd>
            <dd class="tabular-nums text-muted-foreground">{{ cell.detail }}</dd>
          </div>
        </dl>
      </div>
      <p class="text-xs text-muted-foreground">
        速度按{{ scopeLabel }}总输出 token ÷ 对应总时长加权；首字与成图时刻取最近秩 P95。只在同一口径内比较。
      </p>
      <p v-if="excludedCount > 0" class="text-xs text-muted-foreground" data-testid="output-speed-excluded">
        未计入整次平均：<span v-for="(item, index) in excluded" :key="item.key"
          >{{ index > 0 ? '，' : '' }}{{ item.text }}</span
        >
      </p>
    </template>
  </section>
</template>
