<script setup lang="ts">
import type { HTMLAttributes } from 'vue'
import { cn } from '@/lib/utils'

defineOptions({ inheritAttrs: false })

const model = defineModel<string>({ default: '' })

const props = defineProps<{
  class?: HTMLAttributes['class']
}>()
</script>

<template>
  <textarea
    v-model="model"
    v-bind="$attrs"
    data-slot="textarea"
    :class="
      cn(
        'flex min-h-32 w-full rounded-md border border-input bg-card px-3 py-2 font-mono text-xs leading-5 text-foreground placeholder:text-muted-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring disabled:cursor-not-allowed disabled:opacity-60',
        props.class,
      )
    "
  />
</template>
