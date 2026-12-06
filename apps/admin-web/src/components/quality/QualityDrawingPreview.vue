<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { Eye, ImageOff } from '@lucide/vue'
import { Button } from '@/components/ui/button'
import {
  drawingPreviewUrl,
  type DrawingPreviewRef,
  type DrawingSampleStatus,
} from '@/lib/quality-card'
import { outcomeCopy } from '@/lib/quality-format'

// HTML 绘画的小状态条：
// - 默认只展示本轮样本状态，不挂载任何图片。
// - 只有悬停、键盘聚焦或触屏点按这条状态条，才按需挂载同源静态 PNG。
// - 图片地址只由任务、轮次和样本 ID 构造；不解析、不执行、不内嵌原始 HTML，
//   也不从用户或证据里取任意 URL。
// - 关闭、失焦离开或切换证据时立刻卸载图片，不保留上一轮的图。

const props = defineProps<{
  round: number | null
  samples: DrawingSampleStatus[]
  preview: DrawingPreviewRef | null
}>()

const open = ref(false)
const pinned = ref(false)
const failed = ref(false)

const url = computed(() =>
  props.preview
    ? drawingPreviewUrl(props.preview.jobId, props.preview.round, props.preview.sampleId)
    : null,
)

const counts = computed(() => {
  let passed = 0
  let failedCount = 0
  let pending = 0
  for (const sample of props.samples) {
    if (sample.outcome === 'passed') passed += 1
    else if (sample.outcome === 'failed') failedCount += 1
    else if (sample.outcome === 'insufficient_evidence') pending += 1
  }
  return { passed, failed: failedCount, pending }
})

const barLabel = computed(() => {
  if (props.samples.length === 0) return '本轮没有 HTML 绘画样本'
  const parts = props.samples.map((sample, index) => {
    const copy = outcomeCopy(sample.outcome)
    return `样本 ${index + 1} ${sample.sampleId}：${copy.text}${sample.completed ? '' : '（未完成）'}`
  })
  return `HTML 绘画样本状态：${parts.join('；')}`
})

const canPreview = computed(() => props.preview !== null && url.value !== null)
const hasPreview = computed(() => props.preview !== null)

function show() {
  if (!canPreview.value) return
  failed.value = false
  open.value = true
}

function hide() {
  if (pinned.value) return
  open.value = false
}

function toggle() {
  if (!canPreview.value) return
  if (pinned.value) {
    pinned.value = false
    open.value = false
    return
  }
  pinned.value = true
  show()
}

function onPointerEnter(event: PointerEvent) {
  if (event.pointerType === 'touch') return
  show()
}

function onPointerLeave(event: PointerEvent) {
  if (event.pointerType === 'touch') return
  hide()
}

function onFocus() {
  show()
}

function onBlur() {
  hide()
}

function onKeydown(event: KeyboardEvent) {
  if (event.key === 'Escape') {
    pinned.value = false
    open.value = false
  }
}

function tone(sample: DrawingSampleStatus): string {
  switch (sample.outcome) {
    case 'passed':
      return 'bg-success'
    case 'failed':
      return 'bg-danger'
    case 'insufficient_evidence':
      return 'bg-warning'
    case 'budget_exhausted':
      return 'bg-warning/70'
    default:
      return 'bg-muted-foreground/60'
  }
}

watch(
  () => [props.round, props.preview?.jobId, props.preview?.round, props.preview?.sampleId],
  () => {
    // 切换证据或轮次时，关闭旧图，避免把上一轮的预览留在新卡片上。
    open.value = false
    pinned.value = false
    failed.value = false
  },
)
</script>

<template>
  <div class="space-y-1.5" data-testid="drawing-status">
    <button
      v-if="canPreview"
      type="button"
      class="group flex w-full items-center gap-2 rounded-md border border-transparent px-1 py-1 text-left transition-colors hover:border-input focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
      data-testid="drawing-status-toggle"
      :aria-expanded="open"
      :aria-label="`${barLabel}。悬停、聚焦或点按查看静态预览`"
      @pointerenter="onPointerEnter"
      @pointerleave="onPointerLeave"
      @focus="onFocus"
      @blur="onBlur"
      @click="toggle"
      @keydown="onKeydown"
    >
      <span class="flex h-2 min-w-0 flex-1 gap-0.5 overflow-hidden rounded-full" aria-hidden="true">
        <span
          v-for="(sample, index) in samples"
          :key="`${sample.sampleId}-${index}`"
          class="h-full min-w-1 flex-1 rounded-full"
          :class="tone(sample)"
        />
      </span>
      <span class="flex shrink-0 items-center gap-1 text-[11px] text-muted-foreground">
        <Eye class="size-3.5" aria-hidden="true" />
        {{ open ? '收起预览' : '静态预览' }}
      </span>
    </button>
    <div
      v-else
      class="flex h-2 gap-0.5 overflow-hidden rounded-full"
      role="img"
      :aria-label="barLabel"
      data-testid="drawing-status-bar"
    >
      <span
        v-for="(sample, index) in samples"
        :key="`${sample.sampleId}-${index}`"
        class="h-full min-w-1 flex-1 rounded-full"
        :class="tone(sample)"
      />
    </div>

    <p class="text-[11px] text-muted-foreground tabular-nums">
      <template v-if="round !== null">第 {{ round }} 轮 · </template>
      样本 {{ samples.length }} 个 ·
      通过 {{ counts.passed }} · 未通过 {{ counts.failed }} · 待复核 {{ counts.pending }}
    </p>

    <p v-if="!hasPreview" class="text-[11px] text-muted-foreground" data-testid="drawing-no-preview">
      当前证据没有静态预览。
    </p>
    <p
      v-else-if="!url"
      class="text-[11px] text-warning"
      data-testid="drawing-invalid-preview"
    >
      预览引用无效，已阻止加载；样本状态仍以服务端证据为准。
    </p>

    <div v-else-if="open" class="space-y-1" data-testid="drawing-preview">
      <p v-if="failed || !url" class="flex items-start gap-1.5 text-[11px] text-warning" data-testid="drawing-preview-error">
        <ImageOff class="mt-0.5 size-3.5 shrink-0" aria-hidden="true" />
        静态预览不可用：可能尚未生成、已过期或当前不可读。样本状态与测项结果不受影响。
      </p>
      <template v-else>
        <img
          :src="url"
          alt="HTML 绘画静态预览（独立 PNG）"
          class="max-h-56 w-auto max-w-full rounded-md border bg-muted/30 object-contain"
          data-testid="drawing-preview-image"
          decoding="async"
          referrerpolicy="no-referrer"
          @error="failed = true"
        />
        <p class="text-[11px] text-muted-foreground">
          独立静态 PNG；不执行、不嵌入原始 HTML。
        </p>
      </template>
    </div>

    <div v-if="canPreview && open" class="flex justify-end">
      <Button
        variant="ghost"
        size="sm"
        class="min-h-7 px-1.5 text-[11px]"
        data-testid="drawing-preview-close"
        @click="pinned = false; open = false"
      >
        关闭预览
      </Button>
    </div>
  </div>
</template>
