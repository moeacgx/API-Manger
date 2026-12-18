<script setup lang="ts">
import { computed, onActivated, onDeactivated, ref, shallowRef, watch } from 'vue'
import { ChevronRight, LayoutGrid, List, Search } from '@lucide/vue'
import { CatalogApiError, fetchModelDirectory, type ModelDirectory, type TagItem } from '@/api/catalog'
import { describeCatalogError, isRetryable } from '@/lib/catalog-error'
import { formatMultiplier } from '@/lib/catalog-format'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import ModelLogo from './ModelLogo.vue'
import { loadModelCosts, type ModelCost } from '@/lib/catalog-costs'
import DirectoryChips from './DirectoryChips.vue'
import CatalogPagination from './CatalogPagination.vue'

const props = defineProps<{ tags: TagItem[]; reloadToken: number }>()
const emit = defineEmits<{ groups: [key: string, tag: string]; detail: [key: string] }>()
const draft = ref('')
const query = ref('')
const vendor = ref('')
const tag = ref('')
const compact = ref(false)
const costs = shallowRef(new Map<string, ModelCost>())
const page = ref(1)
const limit = 25
const descending = ref(false)
const data = shallowRef<ModelDirectory>()
const vendors = shallowRef<ModelDirectory['vendors']>([])
const error = shallowRef<CatalogApiError | null>(null)
const active = ref(true)
const retry = ref(0)
const filtered = computed(() => vendor.value || tag.value || query.value)
onDeactivated(() => { active.value = false })
onActivated(() => { active.value = true })
function reset() {
  draft.value = query.value = vendor.value = tag.value = ''
  page.value = 1
  descending.value = false
}
function search() {
  query.value = draft.value.trim()
  page.value = 1
  retry.value++
}
watch([active, query, vendor, tag, page, descending, retry, () => props.reloadToken], async (_, __, cleanup) => {
  costs.value = new Map()
  if (!active.value) return
  const controller = new AbortController()
  cleanup(() => controller.abort())
  data.value = undefined
  error.value = null
  try {
    const result = await fetchModelDirectory({ q: query.value, vendor: vendor.value, tag_key: tag.value,
      sort: descending.value ? 'multiplier_desc' : 'multiplier', page: page.value, limit },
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
      if (result.items.length) {
        // 财务读取失败时仍可浏览模型和报价。
        const values = await loadModelCosts(result.items.map(row => row.key), controller.signal)
          .catch(() => new Map<string, ModelCost>())
        if (!controller.signal.aborted) costs.value = values
      }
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
      <div class="flex flex-wrap items-center justify-between gap-2 text-sm">
        <span class="text-muted-foreground">共 {{ data.total }} 个模型</span>
        <div class="flex items-center gap-1">
          <Button size="sm" variant="ghost" @click="descending = !descending; page = 1">最低倍率 {{ descending ? '↓' : '↑' }}</Button>
          <div role="group" aria-label="展示方式" class="flex rounded-lg bg-muted p-1">
            <Button size="sm" :variant="compact ? 'ghost' : 'outline'" :aria-pressed="!compact" @click="compact = false">
              <LayoutGrid aria-hidden="true" />卡片
            </Button>
            <Button size="sm" :variant="compact ? 'outline' : 'ghost'" :aria-pressed="compact" @click="compact = true">
              <List aria-hidden="true" />紧凑列表
            </Button>
          </div>
        </div>
      </div>
      <table class="block w-full text-left text-sm tabular-nums" aria-label="模型与倍率" data-testid="model-lines-table">
        <tbody class="models grid gap-3" :class="{ compact }">
          <tr v-for="row in data.items" :key="row.key" class="model grid min-w-0 items-center gap-3 rounded-xl border bg-card p-4 hover:border-primary/50">
            <td class="identity flex min-w-0 items-center gap-3">
              <ModelLogo :model="row.key" :vendor="row.vendor" />
              <div class="min-w-0">
                <button class="text-left text-base font-semibold [overflow-wrap:anywhere] hover:text-primary hover:underline"
                  :aria-label="`查看 ${row.name} 的线路详情`" @click="emit('detail', row.key)">{{ row.name }}</button>
                <p class="text-xs text-muted-foreground">{{ row.sites }} 个站点 · {{ row.groups }} 个分组</p>
              </div>
            </td>
            <td class="min-w-0 [overflow-wrap:anywhere]">
              <div class="mb-1 text-xs text-muted-foreground">最低倍率</div>
              <strong v-if="row.minimum != null" class="text-lg text-primary">{{ formatMultiplier(row.minimum) ?? '—' }}</strong>
              <strong v-else-if="row.effective_minimum != null" class="text-primary">折算 {{ formatMultiplier(row.effective_minimum) }}</strong>
              <span v-else>—</span>
            </td>
            <td class="min-w-0 [overflow-wrap:anywhere]">
              <div class="mb-1 text-xs text-muted-foreground">综合倍率</div>
              <template v-if="costs.has(row.key)">
                <strong class="text-lg">{{ costs.get(row.key)?.value }}</strong>
                <small class="block text-xs text-muted-foreground">{{ costs.get(row.key)?.coverage }}</small>
              </template>
              <span v-else class="text-sm text-muted-foreground">待核对</span>
            </td>
            <td class="action">
              <Button variant="ghost" size="sm" class="text-primary" :aria-label="`查看 ${row.name} 的 ${row.groups} 个分组`"
                @click="emit('groups', row.key, tag)">查看分组<ChevronRight aria-hidden="true" /></Button>
            </td>
          </tr>
        </tbody>
      </table>
      <CatalogPagination :page="page" :limit="limit" :total="data.total" :count="data.items.length" @page="page = $event" />
    </template>
  </section>
</template>

<style scoped>
.models { grid-template-columns: repeat(auto-fill, minmax(min(100%, 21rem), 1fr)); }
.model { grid-template-columns: repeat(2, minmax(0, 1fr)) auto; }
.identity { grid-column: 1 / -1; }
.action { justify-self: end; }
.compact { grid-template-columns: 1fr; gap: .375rem; }
.compact .model { padding-block: .625rem; }
@media (min-width: 48rem) {
  .compact .model { grid-template-columns: minmax(0, 2fr) minmax(0, 1fr) minmax(0, 1.5fr) auto; }
  .compact .identity { grid-column: auto; }
}
@media (max-width: 24rem) {
  .model { grid-template-columns: repeat(2, minmax(0, 1fr)); }
  .action { grid-column: 1 / -1; }
}
</style>
