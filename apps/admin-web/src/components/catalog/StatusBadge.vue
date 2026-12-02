<script setup lang="ts">
import type { Component } from 'vue'
import { Badge, type BadgeVariants } from '@/components/ui/badge'

// 状态同时给图标和文字：去掉颜色也能读懂。
defineProps<{
  tone?: BadgeVariants['variant']
  icon?: Component
}>()
</script>

<template>
  <Badge :variant="tone">
    <component :is="icon" v-if="icon" aria-hidden="true" />
    <slot />
  </Badge>
</template>
