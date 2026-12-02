<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { RotateCcw, Search } from '@lucide/vue'
import type { TagItem } from '@/api/catalog'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import type { CatalogTab } from '@/composables/useCatalog'

const props = defineProps<{
  tab: CatalogTab
  q: string
  categoryKey: string | null
  tagKey: string | null
  modelKey: string | null
  categories: string[]
  tags: TagItem[]
  disabled?: boolean
}>()

const emit = defineEmits<{
  search: [q: string]
  category: [key: string | null]
  tag: [key: string]
  clear: []
  'clear-model': []
}>()

const draft = ref(props.q)
watch(
  () => props.q,
  (value) => {
    draft.value = value
  },
)

const placeholder = computed(() =>
  props.tab === 'models' ? '搜索模型名称或稳定键' : '搜索站名、入口或分组名',
)

function submit() {
  emit('search', draft.value)
}

const chipClass =
  'inline-flex min-h-9 items-center gap-1.5 rounded-full border border-border bg-card px-3 py-1 text-sm text-foreground transition-colors hover:bg-accent hover:text-accent-foreground aria-pressed:border-primary aria-pressed:bg-accent aria-pressed:text-accent-foreground disabled:pointer-events-none disabled:opacity-60'
</script>

<template>
  <div class="space-y-3 rounded-lg border bg-card p-4">
    <form role="search" class="flex flex-wrap items-end gap-2" @submit.prevent="submit">
      <div class="min-w-48 flex-1">
        <label for="catalog-search" class="sr-only">
          {{ tab === 'models' ? '搜索模型' : '搜索站点' }}
        </label>
        <Input
          id="catalog-search"
          v-model="draft"
          type="search"
          :placeholder="placeholder"
          :disabled="disabled"
          autocomplete="off"
        />
      </div>
      <Button type="submit" variant="outline" :disabled="disabled">
        <Search aria-hidden="true" />
        搜索
      </Button>
      <Button
        v-if="q || categoryKey || tagKey || modelKey"
        type="button"
        variant="ghost"
        :disabled="disabled"
        @click="emit('clear')"
      >
        <RotateCcw aria-hidden="true" />
        清除筛选
      </Button>
    </form>

    <div v-if="modelKey" class="flex flex-wrap items-center gap-2 text-sm">
      <span class="text-muted-foreground">只看模型</span>
      <code class="rounded border border-border bg-muted px-1.5 py-0.5 text-xs">{{ modelKey }}</code>
      <Button type="button" variant="ghost" size="sm" @click="emit('clear-model')">
        取消模型筛选
      </Button>
    </div>

    <template v-if="tab === 'models'">
      <div class="flex flex-wrap items-center gap-2" role="group" aria-label="按用途分类筛选">
        <span class="text-xs font-medium text-muted-foreground">用途</span>
        <button
          type="button"
          :class="chipClass"
          :aria-pressed="categoryKey === null"
          :disabled="disabled"
          @click="emit('category', null)"
        >
          全部
        </button>
        <button
          v-for="key in categories"
          :key="key"
          type="button"
          :class="chipClass"
          :aria-pressed="categoryKey === key"
          :disabled="disabled"
          @click="emit('category', categoryKey === key ? null : key)"
        >
          <code class="text-xs">{{ key }}</code>
        </button>
      </div>

      <div v-if="tags.length" class="flex flex-wrap items-center gap-2" role="group" aria-label="按细标签筛选">
        <span class="text-xs font-medium text-muted-foreground">标签</span>
        <button
          v-for="tag in tags"
          :key="tag.key"
          type="button"
          :class="chipClass"
          :aria-pressed="tagKey === tag.key"
          :disabled="disabled"
          :title="`${tag.name}（${tag.key}）`"
          @click="emit('tag', tag.key)"
        >
          {{ tag.name }}
          <code class="text-xs text-muted-foreground">{{ tag.key }}</code>
        </button>
      </div>
    </template>
  </div>
</template>
