<script setup lang="ts">
import type { HTMLAttributes } from 'vue'
import { CheckboxIndicator, CheckboxRoot } from 'reka-ui'
import { Check } from '@lucide/vue'
import { cn } from '@/lib/utils'

const model = defineModel<boolean>({ default: false })

const props = defineProps<{
  id?: string
  disabled?: boolean
  class?: HTMLAttributes['class']
}>()
</script>

<template>
  <CheckboxRoot
    :id="props.id"
    v-model="model"
    :disabled="props.disabled"
    data-slot="checkbox"
    :class="
      cn(
        'grid size-5 shrink-0 place-items-center rounded border border-input bg-card text-primary-foreground data-[state=checked]:border-primary data-[state=checked]:bg-primary',
        props.class,
      )
    "
  >
    <CheckboxIndicator class="grid place-items-center">
      <Check class="size-3.5" aria-hidden="true" />
    </CheckboxIndicator>
  </CheckboxRoot>
</template>
