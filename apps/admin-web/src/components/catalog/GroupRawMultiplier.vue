<script setup lang="ts">
import type { GroupInfo } from '@/api/catalog'
import { formatMultiplier } from '@/lib/catalog-format'

defineProps<{ group: GroupInfo }>()
</script>

<template>
  <p class="mt-1 text-xs font-medium tabular-nums text-foreground">
    原始倍率 {{ formatMultiplier(group.raw_multiplier) ?? '未知' }}
  </p>
</template>
