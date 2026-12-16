<script setup lang="ts">
import type { GroupRawSource } from '@/api/catalog'
import { formatTimestamp, groupRawSourceKey } from '@/lib/catalog-format'

defineProps<{ sources: GroupRawSource[] }>()
</script>

<template>
  <div v-if="sources.length" class="mt-2 space-y-0.5 text-[11px] text-muted-foreground">
    <p>原始倍率为历史归档，不代表实时值或核验报价。读取历史原值无需登录上游。</p>
    <p v-for="(source, index) in sources" :key="groupRawSourceKey(source)" class="break-words">
      来源 {{ index + 1 }} · {{ source.source }} · 渠道 {{ source.channel_id }} · 归档导出 {{ formatTimestamp(source.captured_at) }}
    </p>
  </div>
</template>
