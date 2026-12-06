<script setup lang="ts">
import { computed, onBeforeUnmount, ref, useId } from 'vue'
import type { HTMLAttributes } from 'vue'
import { Info } from '@lucide/vue'
import { PopoverAnchor, PopoverContent, PopoverPortal, PopoverRoot } from 'reka-ui'
import { cn } from '@/lib/utils'

// 口径说明入口：默认只显示一个 i 图标，解释文字收进弹出层。
// 三种触发都要能用：
// - 鼠标：悬停图标即预览，移开后收起；移入弹出层不会立刻消失。
// - 键盘：聚焦图标即展开，Tab 离开（blur）收起，Esc 关闭。
// - 触屏：点顿图标打开并固定，再次点按或点空白处收起。
// 图标按钮有稳定名称、焦点样式和 aria-expanded/aria-controls/aria-describedby，
// 弹出层本身带 aria-label；不依赖颜色或悬停也能读到必要信息。
// 这里仅管理本地开关状态，不发起任何请求，也不改变页面读取时机。

const props = withDefaults(
  defineProps<{
    /** 帮助入口的可访问名称，同时作为弹出层的标题。 */
    label: string
    side?: 'top' | 'right' | 'bottom' | 'left'
    align?: 'start' | 'center' | 'end'
    class?: HTMLAttributes['class']
  }>(),
  { side: 'bottom', align: 'start' },
)

const open = ref(false)
/** 点击/点按后固定展开；悬停预览不会被移开鼠标立刻收起。 */
const pinned = ref(false)
let closeTimer: ReturnType<typeof setTimeout> | null = null

const uid = useId()
const buttonId = `help-trigger-${uid}`
const panelId = `help-panel-${uid}`
const describedBy = computed(() => (open.value ? panelId : undefined))

function cancelClose() {
  if (closeTimer !== null) {
    clearTimeout(closeTimer)
    closeTimer = null
  }
}

function show() {
  cancelClose()
  open.value = true
}

// 悬停离开留一点余量，方便把指针移到弹出层里继续读。
function scheduleHide() {
  cancelClose()
  if (pinned.value) return
  closeTimer = setTimeout(() => {
    closeTimer = null
    if (!pinned.value) open.value = false
  }, 120)
}

/** 悬停自动展开；触屏的 pointerenter 交给点按处理，避免一点就闪开。 */
function onPointerEnter(event: PointerEvent) {
  if (event.pointerType === 'touch') return
  show()
}

function onPointerLeave(event: PointerEvent) {
  if (event.pointerType === 'touch') return
  scheduleHide()
}

function onFocus() {
  show()
}

function onBlur() {
  // 焦点仍在组件内部（例如点了弹出层）时不收起。
  scheduleHide()
}

function togglePin() {
  pinned.value = !pinned.value
  if (pinned.value) show()
  else open.value = false
}

// Reka 的 Esc 与外部点按会通过 update:open 回收展开态；同步取消固定。
function onOpenChange(next: boolean) {
  open.value = next
  if (!next) pinned.value = false
}

onBeforeUnmount(cancelClose)
</script>

<template>
  <PopoverRoot :open="open" @update:open="onOpenChange">
    <PopoverAnchor as-child>
      <button
        :id="buttonId"
        type="button"
        :aria-label="`${label}：说明`"
        aria-haspopup="dialog"
        :aria-expanded="open ? 'true' : 'false'"
        :aria-controls="open ? panelId : undefined"
        :aria-describedby="describedBy"
        :class="
          cn(
            'inline-flex size-5 shrink-0 items-center justify-center rounded text-muted-foreground transition-colors hover:text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring',
            props.class,
          )
        "
        @pointerenter="onPointerEnter"
        @pointerleave="onPointerLeave"
        @pointerdown.stop
        @focus="onFocus"
        @blur="onBlur"
        @click="togglePin"
      >
        <!-- 入口图标可换成结果符号；换成符号时仍由外层 aria-label 提供名称。 -->
        <slot name="icon">
          <Info class="size-3.5" aria-hidden="true" />
        </slot>
      </button>
    </PopoverAnchor>
    <PopoverPortal>
      <PopoverContent
        :id="panelId"
        :aria-label="label"
        :side="side"
        :align="align"
        :side-offset="6"
        class="z-50 w-72 max-w-[calc(100vw-2rem)] rounded-md border bg-card p-3 text-[11px] leading-5 text-muted-foreground shadow-md"
        @open-auto-focus="(event: Event) => event.preventDefault()"
        @close-auto-focus="(event: Event) => event.preventDefault()"
        @pointerenter="show"
        @pointerleave="onPointerLeave"
      >
        <slot />
      </PopoverContent>
    </PopoverPortal>
  </PopoverRoot>
</template>
