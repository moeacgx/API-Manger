<script setup lang="ts">
import type { HTMLAttributes } from 'vue'
import { Label } from 'reka-ui'
import { cn } from '@/lib/utils'

const props = defineProps<{
  for?: string
  class?: HTMLAttributes['class']
}>()
</script>

<template>
  <Label
    :for="props.for"
    data-slot="label"
    :class="cn('text-sm font-medium text-foreground select-none', props.class)"
  >
    <slot />
  </Label>
</template>
