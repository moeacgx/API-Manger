<script setup lang="ts">
import { computed, ref, shallowRef, watch } from 'vue'
import { CatalogApiError, fetchGroupCatalog, fetchTags, type TagItem, type GroupCatalogResult, type SiteSummary } from '@/api/catalog'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { describeCatalogError, isRetryable } from '@/lib/catalog-error'
import { formatMultiplier } from '@/lib/catalog-format'
import CatalogPagination from './CatalogPagination.vue'
import GroupTokenIcon from './GroupTokenIcon.vue'
import DirectoryChips from './DirectoryChips.vue'
import VendorLogo from './VendorLogo.vue'

const props = defineProps<{
  site: SiteSummary
  accountId: string
  syncRevision?: string
  tokenGroups?: ReadonlySet<string>
  previousTokens?: boolean
}>()
const emit = defineEmits<{ detail: [groupId: string]; stale: [] }>()
const limit = 12
const compact = ref(false)
const sourceRecords = ref(false)
const page = ref(1)
const draft = ref('')
const query = ref('')
const section = ref('all')
const tag = ref('')
const tags = ref<TagItem[]>([])
const labels = computed(() => new Map(tags.value.map(t => [t.key, t.name])))
watch(() => props.site.id, async (_, __, cleanup) => {
  const controller = new AbortController()
  cleanup(() => controller.abort())
  tag.value = ''
  tags.value = []
  try {
    const data = await fetchTags({ signal: controller.signal })
    if (!controller.signal.aborted) tags.value = data.items
  } catch {
    // 标签名暂时不可用时仍可浏览分组。
  }
}, { immediate: true })
const selectedModel = ref('')
const retry = ref(0)
const error = ref('')
const retryable = ref(false)
const result = shallowRef<GroupCatalogResult | null>(null)
const sections = shallowRef<NonNullable<GroupCatalogResult['sections']>>([])
const choices = computed(() => [{ key: 'all', name: '全部', count: sections.value.reduce((n, s) => n + s.count, 0) }, ...sections.value])
const cards = computed(() => sections.value.map(s => ({ ...s,
  rows: result.value?.items.filter(row => row.section_key === s.key) ?? [],
})).filter(s => s.rows.length))

function showModel(key: string) {
  selectedModel.value = key
  draft.value = ''
  select('all')
}

function listingStatus(listed: boolean | null) {
  if (props.syncRevision) return '上游组内列出（账号快照）'
  if (listed === true) return '本地目录已上架'
  if (listed === false) return '本地目录未上架'
  return '上架状态未知'
}

function select(key: string) {
  page.value = 1
  section.value = key
  query.value = draft.value.trim()
}
watch(draft, (_, __, cleanup) => {
  const timer = setTimeout(() => {
    if (draft.value.trim() !== query.value) select(section.value)
  }, 250)
  cleanup(() => clearTimeout(timer))
})

watch([() => props.site.id, () => props.accountId], () => {
  sourceRecords.value = false
})

watch([() => props.site.id, () => props.accountId, () => props.syncRevision, sourceRecords, page, query, section, tag, selectedModel, retry], async (_, __, cleanup) => {
  const controller = new AbortController()
  const { signal } = controller
  cleanup(() => controller.abort())
  result.value = null
  error.value = ''
  const { site, accountId, syncRevision } = props
  try {
    const data = await fetchGroupCatalog({ site_id: site.id, account_id: accountId || undefined,
      source_records: !!accountId && sourceRecords.value,
      sync_revision: syncRevision, model_key: selectedModel.value || undefined,
      scope: 'all', section: section.value, tag_key: tag.value || undefined, page: page.value, limit, q: query.value || undefined }, { signal })
    if (signal.aborted) return
    const keys = new Set(data.sections?.map(s => s.key))
    if (data.sync_revision !== syncRevision || data.page !== page.value || data.limit !== limit || !Number.isSafeInteger(data.total) || data.total < 0 ||
      !Array.isArray(data.sections) || keys.size !== data.sections.length ||
      data.sections.some(s => !s.name || !Number.isSafeInteger(s.count) || s.count < 1) ||
      data.items.some(row => row.site_id !== site.id || !row.section_key || !keys.has(row.section_key) ||
        (section.value !== 'all' && row.section_key !== section.value) ||
        (selectedModel.value && !row.model_keys.includes(selectedModel.value)) ||
        (accountId && (row.account_id !== accountId || row.record_kind !== 'account_group')))) {
      throw new CatalogApiError('invalid_response')
    }
    sections.value = data.sections
    if (page.value > 1 && !data.items.length) page.value = 1
    else result.value = data
  } catch (reason) {
    if (signal.aborted) return
    sections.value = []
    error.value = reason instanceof CatalogApiError && reason.kind === 'failed' && reason.status
      ? `分组暂时无法读取（HTTP ${reason.status}）`
      : describeCatalogError(reason).title
    retryable.value = isRetryable(reason)
    if (syncRevision && reason instanceof CatalogApiError && reason.kind === 'conflict') emit('stale')
  }
}, { immediate: true })
</script>

<template>
  <div class="min-w-0 space-y-3 text-sm tabular-nums">
    <div v-if="selectedModel" class="flex flex-wrap items-center justify-between gap-2 rounded-md bg-muted p-2">
      <span>当前账号的模型目录 · {{ selectedModel }}</span>
      <Button size="sm" variant="outline" @click="showModel('')">返回全部分组</Button>
    </div>
    <form role="search" class="flex min-w-0 flex-wrap items-center gap-2" @submit.prevent="select(section)">
      <Input v-model="draft" class="min-h-10 min-w-36 flex-1" type="search" aria-label="搜索上游原组名" placeholder="搜索上游原组名" />
      <Button v-if="accountId" size="sm" :variant="sourceRecords ? 'default' : 'outline'" :aria-pressed="sourceRecords"
        @click="sourceRecords = !sourceRecords; select('all')">包含索引已排除的分组</Button>
      <div class="flex rounded-lg border p-0.5" role="group" aria-label="分组布局">
        <Button v-for="mode in [false, true]" :key="String(mode)" type="button" size="sm" :variant="compact === mode ? 'default' : 'ghost'"
          :aria-pressed="compact === mode" @click="compact = mode">{{ mode ? '紧凑列表' : '分区卡片' }}</Button>
      </div>
    </form>
    <div class="grid items-start gap-2">
      <nav v-if="sections.length" aria-label="按模型厂商筛选" class="flex flex-wrap gap-1">
        <Button v-for="choice in choices" :key="choice.key" :aria-pressed="section === choice.key"
          variant="ghost" size="sm" class="h-auto min-h-9 max-w-full justify-between whitespace-normal text-left aria-pressed:bg-muted aria-pressed:text-primary"
          @click="select(choice.key)">
          <VendorLogo :vendor-key="choice.key" :name="choice.name" />
          <span class="min-w-0 [overflow-wrap:anywhere]">{{ choice.name }}</span>
          <span>{{ choice.count }}</span>
        </Button>
      </nav>
      <DirectoryChips v-if="tags.length || tag" :tags="tags" :tag="tag" @tag="tag = $event; select('all')" />
      <div class="min-w-0 space-y-3" :class="{ 'col-span-full': !sections.length }">
        <div v-if="error" role="alert" class="text-destructive">{{ error }} <Button v-if="retryable" size="sm" variant="outline" @click="retry++">重试</Button></div>
        <p v-else-if="!result" role="status" class="text-muted-foreground">正在读取分组…</p>
        <template v-else>
          <p role="status" class="text-xs text-muted-foreground">共 {{ result.total }} 组</p>
          <div v-if="cards.length" class="grid items-start gap-3" :class="{ 'md:grid-cols-2': !compact && cards.length > 1 }">
            <section v-for="card in cards" :key="card.key" class="min-w-0 overflow-hidden rounded-lg border">
              <h3 class="flex items-center gap-2 bg-muted/60 px-3 py-2 font-semibold">
                <VendorLogo :vendor-key="card.key" :name="card.name" />
                <span class="min-w-0 [overflow-wrap:anywhere]">{{ card.name }}</span>
                <span class="ml-auto shrink-0 text-xs font-normal text-muted-foreground">共 {{ card.count }} 组</span>
              </h3>
              <div class="grid grid-cols-[minmax(0,1fr)_25%_25%] gap-1 px-3 py-2 text-xs text-muted-foreground">
                <span>上游原组名</span><span>原始倍率</span><span>{{ selectedModel ? '模型折算倍率' : '最低折算倍率' }}</span>
              </div>
              <details v-for="row in card.rows" :key="row.row_id" class="group border-t">
                <summary class="grid cursor-pointer grid-cols-[minmax(0,1fr)_25%_25%] items-center gap-1 px-3 hover:bg-muted/40 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring"
                  :class="compact ? 'py-1.5' : 'py-3'">
                  <span class="flex min-w-0 flex-wrap items-center gap-1">
                    <span aria-hidden="true" class="shrink-0 group-open:rotate-90">›</span>
                    <span class="min-w-0 [overflow-wrap:anywhere]">{{ row.group_name }}</span>
                    <GroupTokenIcon v-if="row.has_token || (syncRevision && tokenGroups?.has(row.upstream_key))" :previous="!!previousTokens" />
                    <span v-for="key in row.tag_keys.filter(item => (labels.get(item) ?? item) !== row.group_name)" :key="key" class="rounded bg-primary/10 px-1.5 text-xs text-primary">{{ labels.get(key) ?? key }}</span>
                    <span v-if="row.matched_tag && (labels.get(row.matched_tag) ?? row.matched_tag) !== row.group_name" class="rounded bg-muted px-1.5 text-xs">{{ labels.get(row.matched_tag) ?? row.matched_tag }}</span>
                    <span v-if="row.group_description?.trim()" :title="row.group_description"
                      class="line-clamp-1 w-full pl-3 text-xs text-muted-foreground [overflow-wrap:anywhere] group-open:line-clamp-none group-open:whitespace-pre-line">{{ row.group_description }}</span>
                  </span>
                  <span>{{ formatMultiplier(row.raw_multiplier) ?? '未知' }}</span>
                  <strong>{{ formatMultiplier(row.lowest_quote?.effective_multiplier) ?? '—' }}</strong>
                </summary>
                <div class="space-y-1 bg-muted/30 p-3 text-xs leading-relaxed text-muted-foreground">
                  <p v-for="model in row.models" :key="model.key ?? model.name">
                    <Button v-if="syncRevision && model.key && !selectedModel" size="sm" variant="ghost" class="min-h-7 max-w-full whitespace-normal px-1 py-0 text-left text-xs text-primary underline"
                      :aria-label="`查看当前账号中提供 ${model.key} 的分组`" @click="showModel(model.key)">{{ model.key }}</Button>
                    <span v-else>{{ model.key || model.name }}</span> · {{ model.vendor_name || card.name }}
                    · {{ listingStatus(model.listed) }}
                  </p>
                  <p v-if="!row.models.length">暂无关联模型</p>
                  <Button v-if="row.group_id && !syncRevision" size="sm" variant="outline" @click="emit('detail', row.group_id)">查看分组</Button>
                </div>
              </details>
            </section>
          </div>
          <p v-else-if="query || tag || section !== 'all'">没有匹配的分组。<Button variant="ghost" size="sm" @click="draft = ''; tag = ''; select('all')">清空筛选</Button></p>
          <p v-else>当前范围没有已知分组记录。</p>
          <CatalogPagination v-if="result.total > limit" :page="page" :total="result.total" :limit="limit" :count="result.items.length" @page="page = $event" />
        </template>
      </div>
    </div>
  </div>
</template>
