<script setup lang="ts">
import { computed } from 'vue'

// 渠道系列标记：颜色 + 形状（圆/方/菱形）一起区分渠道，不单靠颜色。
// hollow 表示该点样本少：空心。装饰性元素，含义由旁边的文字承担，对读屏隐藏。

const props = defineProps<{ index: number; hollow?: boolean }>()

const SHAPES = ['rounded-full', 'rounded-[2px]', 'rotate-45 rounded-[1px] scale-90'] as const

const shape = computed(() => SHAPES[props.index % SHAPES.length])
const color = computed(() => `var(--chart-${(props.index % 8) + 1})`)
const style = computed(() =>
  props.hollow
    ? { backgroundColor: 'var(--card)', boxShadow: `inset 0 0 0 2px ${color.value}` }
    : { backgroundColor: color.value },
)
</script>

<template>
  <span
    aria-hidden="true"
    class="inline-block size-2.5 shrink-0 align-middle"
    :class="shape"
    :style="style"
  />
</template>
