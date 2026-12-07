<script setup lang="ts">
import type { HTMLAttributes } from 'vue'
import { DialogContent, DialogOverlay, DialogPortal } from 'reka-ui'
import { cn } from '@/lib/utils'

// 抽屉与对话框共用同一个组件：side="right" 为右侧抽屉，默认居中对话框。
// 关闭方式由 Reka 提供：Esc、点击遮罩、关闭按钮；焦点陷阱与返回焦点由组件库负责。
defineOptions({ inheritAttrs: false })

const props = withDefaults(
  defineProps<{
    side?: 'center' | 'right'
    class?: HTMLAttributes['class']
  }>(),
  { side: 'center' },
)
</script>

<template>
  <DialogPortal>
    <DialogOverlay
      class="fixed inset-0 z-50 bg-foreground/40 data-[state=closed]:animate-out data-[state=closed]:fade-out-0 data-[state=open]:animate-in data-[state=open]:fade-in-0"
    />
    <DialogContent
      v-bind="$attrs"
      data-slot="dialog-content"
      :class="
        cn(
          'fixed z-50 flex flex-col border bg-card text-card-foreground shadow-lg focus:outline-none',
          props.side === 'right'
            ? 'inset-y-0 right-0 h-dvh w-full max-w-xl border-l data-[state=closed]:animate-out data-[state=closed]:slide-out-to-right data-[state=open]:animate-in data-[state=open]:slide-in-from-right'
            : 'top-1/2 left-1/2 max-h-[min(88dvh,48rem)] w-[min(92vw,40rem)] -translate-x-1/2 -translate-y-1/2 overflow-y-auto rounded-lg data-[state=closed]:animate-out data-[state=closed]:fade-out-0 data-[state=closed]:zoom-out-95 data-[state=open]:animate-in data-[state=open]:fade-in-0 data-[state=open]:zoom-in-95',
          props.class,
        )
      "
    >
      <slot />
    </DialogContent>
  </DialogPortal>
</template>
