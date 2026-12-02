<script setup lang="ts">
import type { HTMLAttributes } from 'vue'
import { TabsList } from 'reka-ui'
import { cn } from '@/lib/utils'

defineOptions({ inheritAttrs: false })

const props = defineProps<{ class?: HTMLAttributes['class'] }>()
</script>

<template>
  <TabsList
    v-bind="$attrs"
    data-slot="tabs-list"
    :class="cn('inline-flex max-w-full flex-wrap items-center gap-1 rounded-md bg-muted p-1', props.class)"
  >
    <slot />
  </TabsList>
</template>
