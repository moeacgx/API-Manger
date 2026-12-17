<script setup lang="ts">
import { computed } from 'vue'
import { KeyRound } from '@lucide/vue'

const props = defineProps<{ previous: boolean }>()
const label = computed(() => props.previous ? '上次同步时已创建令牌，当前待核实' : '已创建令牌')
</script>

<template>
  <span role="img" :aria-label="label" :title="label" class="inline-flex shrink-0 items-center"
    :class="previous ? 'text-warning' : 'text-primary'">
    <KeyRound :size="14" :stroke-width="2.2" aria-hidden="true" />
  </span>
</template>
