<script setup lang="ts">
import type { HTMLAttributes } from 'vue'
import { TabsContent } from 'reka-ui'
import { cn } from '@/lib/utils'

defineOptions({ inheritAttrs: false })

const props = defineProps<{
  value: string
  forceMount?: boolean
  class?: HTMLAttributes['class']
}>()
</script>

<template>
  <TabsContent
    v-bind="$attrs"
    :value="props.value"
    :force-mount="props.forceMount"
    data-slot="tabs-content"
    :class="cn('focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring', props.class)"
  >
    <slot />
  </TabsContent>
</template>
