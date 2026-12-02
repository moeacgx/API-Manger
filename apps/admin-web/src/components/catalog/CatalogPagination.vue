<script setup lang="ts">
import { computed } from 'vue'
import { ChevronLeft, ChevronRight } from '@lucide/vue'
import { Button } from '@/components/ui/button'

const props = defineProps<{
  page: number
  limit: number
  total: number
  count: number
  disabled?: boolean
}>()

const emit = defineEmits<{ page: [page: number] }>()

// 服务端 total 是这次查询的总数；count 是当前视图实际渲染的条数。
const hasPrevious = computed(() => props.page > 1)
const hasNext = computed(() => props.page * props.limit < props.total)
</script>

<template>
  <nav aria-label="分页" class="flex flex-wrap items-center justify-between gap-3">
    <p class="text-sm text-muted-foreground">
      第 {{ page }} 页 · 本页 {{ count }} 条
      <template v-if="total > 0"> / 共 {{ total }} 条</template>
    </p>
    <div class="flex gap-2">
      <Button
        variant="outline"
        size="sm"
        :disabled="disabled || !hasPrevious"
        @click="emit('page', page - 1)"
      >
        <ChevronLeft aria-hidden="true" />
        上一页
      </Button>
      <Button
        variant="outline"
        size="sm"
        :disabled="disabled || !hasNext"
        @click="emit('page', page + 1)"
      >
        下一页
        <ChevronRight aria-hidden="true" />
      </Button>
    </div>
  </nav>
</template>
