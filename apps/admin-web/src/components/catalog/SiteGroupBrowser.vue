<script setup lang="ts">
import { computed, ref, shallowRef, watch } from 'vue'
import { CatalogApiError, catalogApi, fetchGroupCatalog, type GroupCatalogResult, type GroupInfo, type SiteSummary } from '@/api/catalog'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { describeCatalogError } from '@/lib/catalog-error'
import { formatMultiplier, formatTimestamp, groupRawSources, quotePrimary, rankLines } from '@/lib/catalog-format'
import CatalogPagination from './CatalogPagination.vue'
import GroupRawMultiplier from './GroupRawMultiplier.vue'
import GroupRawSources from './GroupRawSources.vue'

const props = defineProps<{ site: SiteSummary; accountId: string }>()
const emit = defineEmits<{ detail: [groupId: string] }>()
const limit = 5
const page = ref(1)
const draft = ref('')
const query = ref('')
const retry = ref(0)
const loading = ref(false)
const error = ref('')
const groups = shallowRef<GroupInfo[]>([])
const directory = shallowRef<GroupCatalogResult | null>(null)
const byDirectory = computed(() => !!props.accountId || props.site.collection_state === 'uncollected')

// 站点详情保留原始归档投影。按账号读取必须由目录服务按两个 ID 过滤，不能按组名拼接。
watch([() => props.site.id, () => props.accountId, () => byDirectory.value ? page.value : 1,
  () => byDirectory.value ? query.value : '', retry], async (_, __, onCleanup) => {
  const controller = new AbortController()
  const { signal } = controller
  onCleanup(() => controller.abort())
  groups.value = []
  directory.value = null
  loading.value = true
  error.value = ''
  const { site, accountId } = props
  try {
    if (byDirectory.value) {
      const result = await fetchGroupCatalog({ site_id: site.id, account_id: accountId || undefined,
        scope: site.collection_state, page: page.value, limit, q: query.value || undefined }, { signal })
      if (signal.aborted) return
      if (result.page !== page.value || result.limit !== limit || !Number.isSafeInteger(result.total) || result.total < 0 ||
        result.items.some(row => row.site_id !== site.id || row.collection_state !== site.collection_state ||
          (accountId ? row.account_id !== accountId || row.record_kind !== 'account_group' : row.account_id != null || row.record_kind === 'account_group'))) {
        throw new CatalogApiError('invalid_response')
      }
      directory.value = result
    } else {
      const result = await catalogApi.fetchSite(site.id, { signal })
      if (signal.aborted) return
      if (result.site.id !== site.id || result.site.collection_state !== site.collection_state || !Array.isArray(result.groups)) {
        throw new CatalogApiError('invalid_response')
      }
      groups.value = result.groups
    }
  } catch (reason) {
    if (!signal.aborted) error.value = describeCatalogError(reason).title
  } finally {
    if (!signal.aborted) loading.value = false
  }
}, { immediate: true })

const filtered = computed(() => {
  const term = query.value.toLowerCase()
  if (!term) return groups.value
  return groups.value.filter(group => [group.name, group.raw_source?.upstream_key]
    .some(name => name?.toLowerCase().includes(term)))
})
const visible = computed(() => filtered.value.slice((page.value - 1) * limit, page.value * limit))
const sources = computed(() => groupRawSources(visible.value))
function lowest(group: GroupInfo) {
  const line = rankLines(group.lines)[0]
  return line ? quotePrimary(line.quote).value : null
}
function search() {
  page.value = 1
  query.value = draft.value.trim()
}
watch(draft, () => { if (!byDirectory.value) search() })
</script>

<template>
  <div class="min-w-0 space-y-3 text-sm">
    <form role="search" class="flex min-w-0 items-center gap-2" @submit.prevent="search">
      <Input v-model="draft" class="min-h-9 min-w-0" type="search" aria-label="搜索当前分组" placeholder="搜索分组" />
      <Button variant="outline" type="submit" size="sm">搜索</Button>
    </form>
    <p v-if="loading" role="status" class="text-muted-foreground">正在读取分组…</p>
    <div v-else-if="error" role="alert" class="space-x-2 text-destructive">
      {{ error }} <Button size="sm" variant="outline" @click="retry++">重试</Button>
    </div>
    <template v-else>
      <p class="text-xs text-muted-foreground">原始倍率来自已有记录，与模型核验报价分开显示。缺少可比报价时折算倍率显示为 —。</p>
      <ul v-if="directory?.items.length" class="divide-y rounded-lg border">
        <li v-for="row in directory.items" :key="row.row_id" class="space-y-1 p-3">
          <div class="flex flex-wrap items-center justify-between gap-1">
            <strong>{{ row.group_name }}</strong>
            <Button v-if="row.group_id" size="sm" variant="ghost" @click="emit('detail', row.group_id)">查看分组</Button>
          </div>
          <p class="text-xs">上游组 {{ row.upstream_key }} · 原始倍率 {{ formatMultiplier(row.raw_multiplier) ?? '未知' }} · 折算倍率 {{ row.quote_state === 'verified' ? formatMultiplier(row.effective_multiplier) ?? '—' : '—' }}</p>
          <p v-for="source in row.source_references" :key="JSON.stringify([source.source, source.stable_id, source.snapshot_id])" class="text-xs text-muted-foreground">
            {{ source.source }} · {{ row.account_source ? '归档导出' : '公开参考' }} {{ formatTimestamp(source.captured_at) }}
          </p>
          <p v-if="!row.source_references?.length" class="text-xs text-muted-foreground">来源及时间未知</p>
        </li>
      </ul>
      <template v-else-if="!directory">
        <GroupRawSources :sources="sources" />
        <ul v-if="visible.length" class="divide-y rounded-lg border">
          <li v-for="group in visible" :key="group.id" class="p-3">
            <div class="flex flex-wrap items-baseline justify-between gap-1">
              <button type="button" class="text-left font-semibold text-primary underline-offset-4 hover:underline focus-visible:outline-ring" @click="emit('detail', group.id)">{{ group.name }}</button>
              <span class="text-xs">最低可比折算倍率 {{ lowest(group) ?? '—' }}</span>
            </div>
            <GroupRawMultiplier :group="group" :sources="sources" />
            <p v-if="!group.raw_source" class="text-xs text-muted-foreground">原始倍率来源及时间未知</p>
          </li>
        </ul>
      </template>
      <p v-if="!(directory?.items.length ?? visible.length)" class="py-3 text-muted-foreground">{{ query ? '没有匹配的分组。' : '当前范围暂无分组记录。' }}</p>
      <CatalogPagination :page="page" :total="directory?.total ?? filtered.length" :limit="limit"
        :count="directory?.items.length ?? visible.length" @page="page = $event" />
    </template>
  </div>
</template>
