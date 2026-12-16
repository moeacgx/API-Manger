<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import { ImageOff, TriangleAlert } from '@lucide/vue'
import { PopoverAnchor, PopoverContent, PopoverPortal, PopoverRoot } from 'reka-ui'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import {
  drawingPreviewUrl,
  type DrawingPreviewRef,
  type DrawingSampleStatus,
} from '@/lib/quality-card'
import { outcomeCopy } from '@/lib/quality-format'

// HTML 绘画的小状态条：
// - 默认只展示样本状态条与各状态计数，不挂载任何图片，也没有整段说明。
// - 只有悬停、键盘聚焦或触屏点按状态条，才在浮层里按需挂载同源静态 PNG；
//   移开（不固定时）、失焦、Esc、再次点按或切换证据都会卸载，只影响展示。
// - 浮层用 Reka Popover（与 HelpTip 同一套 Anchor/Portal/Content）：自动避开视口边缘，
//   不占卡片布局；光标可从状态条移入浮层继续看，聚焦不会被浮层抢走。
// - 图片地址只由任务、轮次和样本 ID 构造；不解析、不执行、不内嵌原始 HTML，
//   也不从用户或证据里取任意 URL。

const props = defineProps<{
  round: number | null
  samples: DrawingSampleStatus[]
  preview: DrawingPreviewRef | null
}>()

const open = ref(false)
const pinned = ref(false)
const failed = ref(false)
const enlarged = ref(false)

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

/** 计数带图标：不靠颜色传达；只列出非零项。 */
const countChips = computed(() =>
  [
    { key: 'passed', n: counts.value.passed, copy: outcomeCopy('passed') },
    { key: 'failed', n: counts.value.failed, copy: outcomeCopy('failed') },
    { key: 'pending', n: counts.value.pending, copy: outcomeCopy('insufficient_evidence') },
  ].filter((chip) => chip.n > 0),
)

const summary = computed(
  () =>
    `${props.round !== null ? `第 ${props.round} 轮 · ` : ''}样本 ${props.samples.length} 个 · 通过 ${counts.value.passed} · 未通过 ${counts.value.failed} · 待复核 ${counts.value.pending}`,
)

const barLabel = computed(() => {
  if (props.samples.length === 0) return 'HTML 绘画：本轮没有样本'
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
  cancelHide()
  if (!open.value) failed.value = false
  open.value = true
}

let hideTimer: ReturnType<typeof setTimeout> | null = null

function cancelHide() {
  if (hideTimer !== null) {
    clearTimeout(hideTimer)
    hideTimer = null
  }
}

/** 留一点余量，让光标能从状态条移入浮层；固定（点按）时不收起。 */
function hide() {
  cancelHide()
  if (pinned.value) return
  hideTimer = setTimeout(() => {
    hideTimer = null
    if (!pinned.value) open.value = false
  }, 120)
}

function close() {
  cancelHide()
  pinned.value = false
  open.value = false
}

/** Reka 的 Esc 与外部点按通过 update:open 回收展开态；同步取消固定。 */
function onOpenChange(next: boolean) {
  if (!next) close()
}

function toggle() {
  if (!canPreview.value) return
  if (pinned.value) {
    close()
    enlarged.value = false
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

function onKeydown(event: KeyboardEvent) {
  if (event.key === 'Escape') close()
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

onBeforeUnmount(cancelHide)

watch(
  () => [props.round, props.preview?.jobId, props.preview?.round, props.preview?.sampleId],
  () => {
    // 切换证据或轮次时，关闭旧图，避免把上一轮的预览留在新卡片上。
    close()
    enlarged.value = false
    failed.value = false
  },
)
</script>

<template>
  <div class="min-w-0" data-testid="drawing-status">
    <PopoverRoot :open="canPreview && open" @update:open="onOpenChange">
      <PopoverAnchor as-child>
        <component
          :is="canPreview ? 'button' : 'div'"
          :type="canPreview ? 'button' : undefined"
          class="flex min-w-0 items-center gap-1.5 rounded-md"
          :class="
            canPreview
              ? 'px-1 py-0.5 transition-colors hover:bg-accent focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring'
              : 'py-0.5'
          "
          :data-testid="canPreview ? 'drawing-status-toggle' : 'drawing-status-bar'"
          :role="canPreview ? undefined : 'img'"
          :aria-label="canPreview ? `${barLabel}。悬停、聚焦或点按查看静态预览` : barLabel"
          :aria-expanded="canPreview ? open : undefined"
          @pointerenter="onPointerEnter"
          @pointerleave="onPointerLeave"
          @pointerdown.stop
          @focus="show"
          @blur="hide"
          @click="toggle"
          @keydown="onKeydown"
        >
          <span class="flex h-2 w-16 gap-0.5 overflow-hidden rounded-full" aria-hidden="true">
            <span
              v-for="(sample, index) in samples"
              :key="`${sample.sampleId}-${index}`"
              class="h-full min-w-1 flex-1 rounded-full"
              :class="tone(sample)"
            />
          </span>
          <span class="flex items-center gap-1.5 text-[11px] tabular-nums" aria-hidden="true">
            <span v-for="chip in countChips" :key="chip.key" class="flex items-center gap-0.5">
              <component :is="chip.copy.icon" class="size-3" />
              {{ chip.n }}
            </span>
          </span>
          <ImageOff
            v-if="!hasPreview"
            class="size-3.5 shrink-0 text-muted-foreground"
            aria-hidden="true"
          />
          <TriangleAlert
            v-else-if="!url"
            class="size-3.5 shrink-0 text-warning"
            aria-hidden="true"
          />
        </component>
      </PopoverAnchor>

      <PopoverPortal>
        <PopoverContent
          side="bottom"
          align="start"
          :side-offset="4"
          :collision-padding="8"
          sticky="always"
          class="z-50 w-64 max-w-[calc(100vw-1rem)] space-y-1.5 rounded-lg border bg-card p-2 shadow-lg"
          data-testid="drawing-preview"
          @open-auto-focus="(event: Event) => event.preventDefault()"
          @close-auto-focus="(event: Event) => event.preventDefault()"
          @pointerenter="show"
          @pointerleave="hide"
          @focusin="show"
        >
          <p
            v-if="failed || !url"
            class="flex items-start gap-1.5 text-[11px] text-warning"
            data-testid="drawing-preview-error"
          >
            <ImageOff class="mt-0.5 size-3.5 shrink-0" aria-hidden="true" />
            静态预览不可用（未生成、已过期或不可读）
          </p>
          <img
            v-else
            :src="url"
            alt="HTML 绘画静态预览（独立 PNG）"
            class="max-h-56 w-full rounded-md border bg-muted/30 object-contain"
            data-testid="drawing-preview-image"
            decoding="async"
            referrerpolicy="no-referrer"
            @error="failed = true"
          />
          <div class="flex justify-end">
            <Button v-if="url && !failed" variant="outline" size="sm" @click="enlarged = true">放大静态预览</Button>
            <Button
              variant="ghost"
              size="sm"
              class="min-h-7 px-1.5 text-[11px]"
              data-testid="drawing-preview-close"
              @click="close"
            >
              关闭预览
            </Button>
          </div>
        </PopoverContent>
      </PopoverPortal>
    </PopoverRoot>
    <Dialog :open="enlarged && canPreview" @update:open="enlarged = $event">
      <DialogContent class="max-w-3xl">
        <DialogTitle>HTML 绘画静态预览</DialogTitle>
        <DialogDescription>仅显示受限 PNG，原始 HTML 不在页面运行。</DialogDescription>
        <p v-if="failed || !url" role="status" class="text-sm text-muted-foreground">预览不可用、已过期或没有读取权限。</p>
        <img v-else :src="url" alt="本轮受限绘画预览" class="max-h-[70vh] w-full object-contain" referrerpolicy="no-referrer" @error="failed = true" />
        <Button variant="outline" @click="enlarged = false">关闭预览</Button>
      </DialogContent>
    </Dialog>

    <!-- 读屏与按需释义：默认视图不占整段文案。 -->
    <span class="sr-only">{{ summary }}</span>
    <span v-if="!hasPreview" class="sr-only" data-testid="drawing-no-preview">当前证据没有静态预览。</span>
    <span v-else-if="!url" class="sr-only" data-testid="drawing-invalid-preview">
      预览引用无效，已阻止加载；样本状态仍以服务端证据为准。
    </span>
  </div>
</template>
