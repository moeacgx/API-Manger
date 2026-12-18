<script setup lang="ts">
import { computed, onActivated, onDeactivated, ref, shallowRef, watch } from 'vue'
import { Search } from '@lucide/vue'
import { CatalogApiError, fetchModelDirectory, type ModelDirectory, type TagItem } from '@/api/catalog'
import { describeCatalogError, isRetryable } from '@/lib/catalog-error'
import { formatMultiplier } from '@/lib/catalog-format'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import DirectoryChips from './DirectoryChips.vue'
import CatalogPagination from './CatalogPagination.vue'

const props = defineProps<{ tags: TagItem[]; categories: string[]; reloadToken: number }>()
const emit = defineEmits<{ groups: [key: string, tag: string]; detail: [key: string] }>()
const draft = ref('')
const query = ref('')
const vendor = ref('')
const tag = ref('')
const category = ref('')
const page = ref(1)
const limit = 25
const descending = ref(false)
const data = shallowRef<ModelDirectory>()
const vendors = shallowRef<ModelDirectory['vendors']>([])
const error = shallowRef<CatalogApiError | null>(null)
const active = ref(true)
const retry = ref(0)
const filtered = computed(() => vendor.value || tag.value || query.value || category.value)
onDeactivated(() => { active.value = false })
onActivated(() => { active.value = true })
function reset() {
  draft.value = query.value = category.value = vendor.value = tag.value = ''
  page.value = 1
  descending.value = false
}
function search() {
  query.value = draft.value.trim()
  page.value = 1
  retry.value++
}
watch([active, query, vendor, tag, category, page, descending, retry, () => props.reloadToken], async (_, __, cleanup) => {
  if (!active.value) return
  const controller = new AbortController()
  cleanup(() => controller.abort())
  data.value = undefined
  error.value = null
  try {
    const result = await fetchModelDirectory({ q: query.value, vendor: vendor.value, tag_key: tag.value,
      category_key: category.value, sort: descending.value ? 'multiplier_desc' : 'multiplier', page: page.value, limit },
      { signal: controller.signal })
    if (controller.signal.aborted) return
    if (result.page !== page.value || result.limit !== limit || !Array.isArray(result.items) ||
        !Number.isSafeInteger(result.total) || result.total < 0 || !Array.isArray(result.vendors) ||
        result.items.some(item => !item.key || typeof item.name !== 'string' || !Number.isSafeInteger(item.groups))) {
      throw new CatalogApiError('invalid_response')
    }
    if (!result.items.length && page.value > 1) page.value = 1
    else {
      data.value = result
      vendors.value = result.vendors
    }
  } catch (cause) {
    if (!controller.signal.aborted) error.value = cause instanceof CatalogApiError ? cause : new CatalogApiError('failed')
  }
}, { immediate: true })
</script>

<template>
  <section class="space-y-3" aria-label="模型目录">
    <form class="flex flex-wrap items-center gap-2" role="search" @submit.prevent="search">
      <Input v-model="draft" type="search" class="min-w-36 flex-1" aria-label="搜索模型" placeholder="搜索模型、站点或分组" />
      <select v-model="category" aria-label="用途" class="h-10 rounded-lg border bg-card px-2 text-sm" @change="page = 1">
        <option value="">全部用途</option><option v-for="key in categories" :key="key" :value="key">{{ key }}</option>
      </select>
      <Button type="submit"><Search aria-hidden="true" />搜索</Button>
      <Button v-if="filtered" type="button" variant="outline" @click="reset">重置</Button>
    </form>
    <DirectoryChips :vendors="vendors" :vendor="vendor" :tags="tags" :tag="tag"
      @vendor="vendor = $event; page = 1" @tag="tag = $event; page = 1" />
    <p v-if="error" role="alert" class="text-sm text-destructive">{{ describeCatalogError(error).title }}<template v-if="error.status">（HTTP {{ error.status }}）</template>
      <Button v-if="isRetryable(error)" variant="outline" @click="retry++">重试</Button></p>
    <p v-else-if="!data" role="status" class="text-sm text-muted-foreground">正在读取模型…</p>
    <p v-else-if="!data.items.length" class="rounded-xl border border-dashed p-8 text-center text-sm">没有符合条件的模型线路</p>
    <template v-else>
      <div class="overflow-x-auto rounded-xl border bg-card">
        <table class="w-full text-left text-sm tabular-nums" data-testid="model-lines-table">
          <thead class="bg-muted/50 text-xs text-muted-foreground"><tr>
            <th class="px-3 py-3">模型名称</th><th class="hidden px-2 sm:table-cell">厂商</th><th class="px-2">站点</th><th class="px-2">分组</th>
            <th class="px-3 text-right" :aria-sort="descending ? 'descending' : 'ascending'">
              <button class="whitespace-nowrap text-primary" @click="descending = !descending; page = 1">最低倍率 {{ descending ? '↓' : '↑' }}</button>
            </th>
          </tr></thead>
          <tbody><tr v-for="row in data.items" :key="row.key" class="border-t hover:bg-muted/30">
            <td class="max-w-64 px-3 py-3 [overflow-wrap:anywhere]"><button class="text-left font-medium hover:underline" :aria-label="`查看 ${row.name} 的分组`" @click="emit('detail', row.key)">{{ row.name }}</button><small class="block text-muted-foreground sm:hidden">{{ row.vendor ?? '未分类' }}</small></td>
            <td class="hidden px-2 sm:table-cell">{{ row.vendor ?? '未分类' }}</td><td class="px-2">{{ row.sites }}</td>
            <td class="px-2"><button class="whitespace-nowrap text-primary hover:underline" :aria-label="`查看 ${row.name} 的 ${row.groups} 个分组`" @click="emit('groups', row.key, tag)">{{ row.groups }} 个分组 ›</button></td>
            <td class="px-3 text-right font-semibold text-primary"><template v-if="row.minimum != null">{{ formatMultiplier(row.minimum) ?? '—' }}</template>
              <span v-else-if="row.effective_minimum != null" class="text-foreground">折算 {{ formatMultiplier(row.effective_minimum) }}</span>
              <template v-else>—</template></td>
          </tr></tbody>
        </table>
      </div>
      <CatalogPagination :page="page" :limit="limit" :total="data.total" :count="data.items.length" @page="page = $event" />
    </template>
  </section>
</template>
