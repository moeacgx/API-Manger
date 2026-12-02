<script setup lang="ts">
import { computed } from 'vue'
import { ExternalLink } from '@lucide/vue'
import { safeExternalUrl } from '@/lib/catalog-format'

const props = defineProps<{
  name: string
  url: string
}>()

// 只有绝对 http/https 且不含账号密码的地址才生成外链；
// 其余（javascript:、data:、相对路径、带 userinfo）只按文本显示。
const href = computed(() => safeExternalUrl(props.url))
</script>

<template>
  <a
    v-if="href"
    :href="href"
    target="_blank"
    rel="noopener noreferrer"
    class="inline-flex items-center gap-1.5 text-sm font-medium text-foreground underline underline-offset-4"
  >
    {{ name }}
    <ExternalLink class="size-3.5" aria-hidden="true" />
    <span class="sr-only">（在新窗口打开）</span>
  </a>
  <span v-else class="inline-flex flex-wrap items-baseline gap-1.5 text-sm">
    <span class="font-medium text-foreground">{{ name }}</span>
    <span class="text-xs text-warning" data-unsafe-link>（来源地址不是可安全打开的链接）</span>
  </span>
</template>
