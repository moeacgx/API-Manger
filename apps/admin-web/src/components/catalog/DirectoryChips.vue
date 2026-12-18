<script setup lang="ts">
import { computed } from 'vue'
import { Button } from '@/components/ui/button'
import type { TagItem } from '@/api/catalog'
import VendorLogo from './VendorLogo.vue'

const props = defineProps<{
  vendors?: { key: string; name: string }[]
  vendor?: string
  tags: TagItem[]
  tag: string
}>()
const emit = defineEmits<{ vendor: [key: string]; tag: [key: string] }>()
const tagChoices = computed(() => [
  { key: '', name: '全部' }, ...props.tags.filter(t => t.active),
  { key: '@pending', name: '待判断' }, { key: '@none', name: '未标记' },
])
const vendorChoices = computed(() => [
  { key: '', name: '全部' }, ...(props.vendors ?? []), { key: 'unknown', name: '未分类' },
])
</script>

<template>
  <div class="grid gap-1 text-sm">
    <div v-if="vendors" role="group" aria-label="厂商" class="flex flex-wrap items-center gap-1">
      <span class="mr-1 text-xs text-muted-foreground">厂商</span>
      <Button v-for="item in vendorChoices" :key="item.key" type="button" size="sm" variant="ghost"
        class="min-h-8 max-w-full gap-1.5 whitespace-normal px-2.5 aria-pressed:bg-primary/10 aria-pressed:text-primary" :aria-pressed="vendor === item.key"
        @click="emit('vendor', item.key)">
        <VendorLogo :vendor-key="item.key" :name="item.name" />
        <span class="min-w-0 [overflow-wrap:anywhere]">{{ item.name }}</span>
      </Button>
    </div>
    <div role="group" aria-label="分组标签" class="flex flex-wrap items-center gap-1">
      <span class="mr-1 text-xs text-muted-foreground">标签</span>
      <Button v-for="item in tagChoices" :key="item.key" type="button" size="sm" variant="ghost"
        class="min-h-8 px-2.5 aria-pressed:bg-primary/10 aria-pressed:text-primary" :aria-pressed="tag === item.key"
        @click="emit('tag', item.key)">{{ item.name }}</Button>
    </div>
  </div>
</template>
