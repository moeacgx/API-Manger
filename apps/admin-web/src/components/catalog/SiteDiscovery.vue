<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { Database, Globe, RefreshCw } from '@lucide/vue'
import { siteEntryText } from '@/lib/catalog-format'
import { Button } from '@/components/ui/button'
import { Dialog, DialogClose, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import type { useSources } from '@/composables/useSources'
import { useCatalog, type CatalogController } from '@/composables/useCatalog'
import CatalogPagination from './CatalogPagination.vue'
import SiteList from './SiteList.vue'
import SourceLink from './SourceLink.vue'
import SourcesPanel from './SourcesPanel.vue'

const props = defineProps<{
  sources: ReturnType<typeof useSources>
  collect: CatalogController['collectSite']
  busy: boolean
  collectingId: string | null
}>()
const emit = defineEmits<{ open: [id: string]; imported: []; 'add-site': [] }>()
const selection = ref('')
const entries = computed(() => props.sources.capabilities.value.phase === 'ready'
  ? props.sources.capabilities.value.data?.sources ?? [] : [])
const current = computed(() => entries.value.find(s => s.id === selection.value) ?? entries.value[0])
const sourceId = computed(() => current.value?.id)
const { sites, view, setTab, setPage, reload } = useCatalog({
  initialTab: 'uncollected', autoLoad: false, discoverySource: () => sourceId.value,
})
const pendingId = ref<string | null>(null)
const candidate = computed(() => sites.value.phase === 'ready' && view.value.tab === 'uncollected'
  ? sites.value.items.find(site => site.id === pendingId.value) : undefined)
watch(sourceId, () => { pendingId.value = null })
void props.sources.loadCapabilities()

function resetPage() {
  if (!sourceId.value) return
  if (view.value.page === 1) void reload()
  else setPage(1)
}
watch(sourceId, resetPage, { immediate: true, flush: 'sync' })
watch(() => sourceId.value && props.sources.attempts.value[sourceId.value]?.state, state => {
  if (state === 'succeeded') resetPage()
})
async function confirmSite() {
  if (!candidate.value || props.busy || props.collectingId) return
  const id = candidate.value.id
  pendingId.value = null
  const source = sourceId.value
  const result = await props.collect(id)
  if (result.ok && source === sourceId.value) resetPage()
}
</script>

<template>
  <section aria-label="站点采集" class="min-w-0 space-y-4">
    <div v-if="entries.length" role="group" aria-label="选择来源" class="flex flex-wrap gap-2">
      <Button v-for="entry in entries" :key="entry.id" :data-provider="entry.kind" :data-source-id="entry.id"
        class="h-auto min-h-11 max-w-full flex-wrap whitespace-normal break-all" :aria-pressed="entry.id === sourceId"
        :variant="entry.id === sourceId ? 'default' : 'outline'" @click="selection = entry.id">
        {{ entry.id }} · {{ entry.acquisition === 'administrator_import' ? 'JSON 导入' : '固定路径' }}
        <span v-if="!entry.enabled">已禁用</span>
        <span v-else-if="!entry.permission_configured">许可未登记或已过期</span>
      </Button>
    </div>
    <p v-if="current?.kind === 'price_ai'" class="text-sm text-muted-foreground">
      <SourceLink name="PriceAI 中转站价格榜" url="https://priceai.cc/api-transit" /> · 公开榜单仅列站名和详情链接，官网入口待核对。
    </p>
    <p v-else-if="current?.kind === 'veridrop'" class="text-sm text-muted-foreground">
      <SourceLink name="Veridrop 榜单" url="https://veridrop.app/leaderboard" /> · 公开榜单核对时返回 403，暂仅支持获准导入。
    </p>
    <p v-if="current?.acquisition === 'administrator_import'" class="text-sm text-muted-foreground">
      请核对来源编号，再选择 UTF-8 JSON 文件（最多 1 MiB）。导入后在未收录列表逐站确认。
    </p>
    <SourcesPanel :sources="sources" :source-id="sourceId" @imported="resetPage(); emit('imported')" />
    <template v-if="sourceId">
      <div class="flex flex-wrap items-center gap-2">
        <Button v-for="tab in (['uncollected', 'collected'] as const)" :key="tab" :data-results="tab"
          :variant="view.tab === tab ? 'default' : 'outline'" :aria-pressed="view.tab === tab" @click="setTab(tab)">
          <Globe v-if="tab === 'uncollected'" aria-hidden="true" /><Database v-else aria-hidden="true" />
          {{ tab === 'uncollected' ? '新增候选（未收录）' : '已收录' }}
        </Button>
        <Button variant="ghost" :disabled="sites.phase === 'loading'" @click="resetPage"><RefreshCw aria-hidden="true" />重读列表</Button>
      </div>
      <SiteList :key="sourceId" :state="sites" :tab="view.tab === 'collected' ? 'collected' : 'uncollected'"
        :has-filters="false" :busy="busy" :collecting-id="collectingId" role="administrator"
        @open="emit('open', $event)" @collect="pendingId = $event" @add-site="emit('add-site')" @retry="reload" />
      <Dialog :open="!!candidate" @update:open="open => { if (!open) pendingId = null }">
        <DialogContent v-if="candidate">
          <div class="space-y-4 break-all p-5">
            <DialogTitle>确认收录 {{ candidate.name }}？</DialogTitle>
            <DialogDescription>来源：{{ sourceId }} · 入口：{{ siteEntryText(candidate.entry_url) }}。仅登记站点，不授权、不试测、不写入下游。</DialogDescription>
            <div class="flex justify-end gap-2">
              <DialogClose as-child><Button variant="outline">取消</Button></DialogClose>
              <Button :disabled="busy || !!collectingId" @click="confirmSite"><Database aria-hidden="true" />确认收录</Button>
            </div>
          </div>
        </DialogContent>
      </Dialog>
      <CatalogPagination v-if="sites.phase === 'ready' && sites.total" :page="sites.page" :limit="sites.limit"
        :total="sites.total" :count="sites.items.length" :disabled="busy" @page="setPage" />
    </template>
  </section>
</template>
