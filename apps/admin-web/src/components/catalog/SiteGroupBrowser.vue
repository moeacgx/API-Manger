<script setup lang="ts">
import { computed, ref, shallowRef, watch } from 'vue'
import { CatalogApiError, fetchGroupCatalog, type GroupCatalogResult, type SiteSummary } from '@/api/catalog'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { describeCatalogError } from '@/lib/catalog-error'
import { formatMultiplier, formatTimestamp } from '@/lib/catalog-format'
import CatalogPagination from './CatalogPagination.vue'

const props = defineProps<{ site: SiteSummary; accountId: string }>()
const emit = defineEmits<{ detail: [groupId: string] }>()
const limit = 12
const compact = ref(false)
const page = ref(1)
const draft = ref('')
const query = ref('')
const section = ref('all')
const retry = ref(0)
const error = ref('')
const result = shallowRef<GroupCatalogResult | null>(null)
const sections = shallowRef<NonNullable<GroupCatalogResult['sections']>>([])
const choices = computed(() => [{ key: 'all', name: '全部', count: sections.value.reduce((n, s) => n + s.count, 0) }, ...sections.value])
const cards = computed(() => sections.value.map(s => ({ ...s,
  rows: result.value?.items.filter(row => row.section_key === s.key) ?? [],
})).filter(s => s.rows.length))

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

watch([() => props.site.id, () => props.accountId, page, query, section, retry], async (_, __, cleanup) => {
  const controller = new AbortController()
  const { signal } = controller
  cleanup(() => controller.abort())
  result.value = null
  error.value = ''
  const { site, accountId } = props
  try {
    const data = await fetchGroupCatalog({ site_id: site.id, account_id: accountId || undefined,
      scope: 'all', section: section.value, page: page.value, limit, q: query.value || undefined }, { signal })
    if (signal.aborted) return
    const keys = new Set(data.sections?.map(s => s.key))
    if (data.page !== page.value || data.limit !== limit || !Number.isSafeInteger(data.total) || data.total < 0 ||
      !Array.isArray(data.sections) || keys.size !== data.sections.length ||
      data.sections.some(s => !s.name || !Number.isSafeInteger(s.count) || s.count < 1) ||
      data.items.some(row => row.site_id !== site.id || !row.section_key || !keys.has(row.section_key) ||
        (section.value !== 'all' && row.section_key !== section.value) ||
        (accountId && (row.account_id !== accountId || row.record_kind !== 'account_group')))) {
      throw new CatalogApiError('invalid_response')
    }
    sections.value = data.sections
    if (page.value > 1 && !data.items.length) page.value = 1
    else result.value = data
  } catch (reason) {
    if (signal.aborted) return
    sections.value = []
    error.value = describeCatalogError(reason).title
  }
}, { immediate: true })
</script>

<template>
  <div class="min-w-0 space-y-3 text-sm tabular-nums">
    <form role="search" class="flex min-w-0 flex-wrap items-center gap-2" @submit.prevent="select(section)">
      <Input v-model="draft" class="min-h-10 min-w-36 flex-1" type="search" aria-label="搜索上游原组名" placeholder="搜索上游原组名" />
      <div class="flex rounded-lg border p-0.5" role="group" aria-label="分组布局">
        <Button v-for="mode in [false, true]" :key="String(mode)" type="button" size="sm" :variant="compact === mode ? 'default' : 'ghost'"
          :aria-pressed="compact === mode" @click="compact = mode">{{ mode ? '紧凑列表' : '分区卡片' }}</Button>
      </div>
    </form>
    <div class="grid items-start gap-3 lg:grid-cols-[10rem_minmax(0,1fr)]">
      <nav v-if="sections.length" aria-label="按模型厂商筛选" class="flex flex-wrap gap-1 lg:flex-col">
        <Button v-for="choice in choices" :key="choice.key" :aria-pressed="section === choice.key"
          variant="ghost" size="sm" class="h-auto min-h-9 max-w-full justify-between whitespace-normal text-left aria-pressed:bg-muted aria-pressed:text-primary"
          @click="select(choice.key)">{{ choice.name }} <span>{{ choice.count }}</span></Button>
        <p class="hidden p-2 text-xs leading-relaxed text-muted-foreground lg:block">统计当前范围全部原组。多厂商组只计入混合，证据不足归入未分类。</p>
      </nav>
      <div class="min-w-0 space-y-3" :class="{ 'col-span-full': !sections.length }">
        <div v-if="error" role="alert" class="text-destructive">{{ error }} <Button size="sm" variant="outline" @click="retry++">重试</Button></div>
        <p v-else-if="!result" role="status" class="text-muted-foreground">正在读取分组…</p>
        <template v-else>
          <p role="status">匹配 {{ result.total }} 组 <span class="text-xs text-muted-foreground">· 展开组名查看归属依据与倍率来源</span></p>
          <div v-if="cards.length" class="grid items-start gap-3" :class="{ 'md:grid-cols-2': !compact && cards.length > 1 }">
            <section v-for="card in cards" :key="card.key" class="min-w-0 overflow-hidden rounded-lg border">
              <h3 class="flex justify-between gap-2 bg-muted/60 px-3 py-2 font-semibold">{{ card.name }}<span class="shrink-0 text-xs font-normal text-muted-foreground">共 {{ card.count }} 组</span></h3>
              <div class="grid grid-cols-[minmax(0,1fr)_25%_25%] gap-1 px-3 py-2 text-xs text-muted-foreground">
                <span>上游原组名</span><span>原始倍率</span><span>最低折算倍率</span>
              </div>
              <details v-for="row in card.rows" :key="row.row_id" class="group border-t">
                <summary class="grid cursor-pointer grid-cols-[minmax(0,1fr)_25%_25%] items-center gap-1 px-3 hover:bg-muted/40 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring"
                  :class="compact ? 'py-1.5' : 'py-3'">
                  <span><span aria-hidden="true" class="mr-1 inline-block group-open:rotate-90">›</span>{{ row.group_name }}</span>
                  <span>{{ formatMultiplier(row.raw_multiplier) ?? '未知' }}</span>
                  <strong>{{ formatMultiplier(row.lowest_quote?.effective_multiplier) ?? '—' }}</strong>
                </summary>
                <div class="space-y-1 bg-muted/30 p-3 text-xs leading-relaxed text-muted-foreground">
                  <p>{{ row.account_name || (row.record_kind === 'public_reference' ? '公开参考' : '站点目录') }} · 上游组 {{ row.upstream_key }}</p>
                  <p v-for="model in row.models" :key="model.key ?? model.name">
                    {{ model.key || model.name }}：{{ model.vendor_name || '证据不足或有冲突' }}
                    · {{ model.key && row.group_vendor_assignments.some(a => a.model_key === model.key) ? '人工判定' : model.vendor_name ? '精确规则匹配' : '规则未确认' }}
                    {{ model.vendor_version ? `v${model.vendor_version}` : '' }}
                  </p>
                  <p v-if="!row.models.length">未找到明确关联的模型，无法核定厂商。</p>
                  <p v-for="source in row.source_references" :key="JSON.stringify([source.source, source.stable_id, source.snapshot_id])">
                    原始倍率 {{ formatMultiplier(source.raw_multiplier) ?? '缺失' }} · {{ source.source }} · {{ row.account_source ? '历史导出' : '公开参考' }} {{ formatTimestamp(source.captured_at) }}
                  </p>
                  <p v-if="!row.source_references.length">缺少原始倍率来源及时间。</p>
                  <p v-if="row.lowest_quote">最低折算倍率来自 {{ row.lowest_quote.model_key }} 的可比报价 · 核验于 {{ formatTimestamp(row.lowest_quote.checked_at) }}</p>
                  <p v-else>缺少有效可比报价，无法展示折算倍率。</p>
                  <Button v-if="row.group_id" size="sm" variant="outline" @click="emit('detail', row.group_id)">查看分组</Button>
                </div>
              </details>
            </section>
          </div>
          <p v-else-if="query || section !== 'all'">没有匹配的分组。<Button variant="ghost" size="sm" @click="draft = ''; select('all')">清空筛选</Button></p>
          <p v-else>当前范围没有已知分组记录。</p>
          <CatalogPagination v-if="result.total > limit" :page="page" :total="result.total" :limit="limit" :count="result.items.length" @page="page = $event" />
        </template>
      </div>
    </div>
    <p class="text-xs text-muted-foreground">仅按目录与历史证据归类，不改变运营分类。当前账号可用分组尚未同步。</p>
  </div>
</template>
