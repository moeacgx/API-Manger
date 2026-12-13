<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Dialog, DialogClose, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import SiteIcon from './SiteIcon.vue'
import {
  fetchGroupCatalog,
  type CatalogApiError,
  type GroupCatalogQuery,
  type GroupCatalogRow,
  type TagItem,
} from '@/api/catalog'

const props = defineProps<{ categories: string[]; tags: TagItem[]; reloadToken: number }>()
const emit = defineEmits<{
  'open-group': [target: { siteId: string; groupId: string }]
  'collect-site': [siteId: string]
}>()

const scopes = [
  { key: 'all', label: '全部分组' },
  { key: 'collected', label: '已收录站点' },
  { key: 'uncollected', label: '未收录站点' },
] as const
type Scope = (typeof scopes)[number]['key']

const scope = ref<Scope>('all')
const q = ref('')
const vendor = ref('')
const platform = ref('')
const categoryKey = ref('')
const tagKey = ref('')
const modelKey = ref('')
const sort = ref<'group' | 'price'>('group')
const page = ref(1)
const pageSize = 25
const rows = ref<GroupCatalogRow[]>([])
const total = ref(0)
const counts = ref({ all: 0, collected: 0, uncollected: 0, unknown: 0 })
const loading = ref(false)
const error = ref<CatalogApiError | null>(null)
const reference = ref<GroupCatalogRow | null>(null)
let generation = 0
let controller: AbortController | null = null

function requestQuery(): GroupCatalogQuery {
  return {
    scope: scope.value,
    q: q.value.trim() || undefined,
    vendor: vendor.value.trim() || undefined,
    platform: platform.value.trim() || undefined,
    category_key: categoryKey.value || undefined,
    tag_key: tagKey.value || undefined,
    model_key: modelKey.value.trim() || undefined,
    sort: sort.value,
    page: page.value,
    limit: pageSize,
  }
}

async function load() {
  controller?.abort()
  const request = new AbortController()
  controller = request
  const current = ++generation
  loading.value = true
  error.value = null
  try {
    const result = await fetchGroupCatalog(requestQuery(), { signal: request.signal })
    if (current !== generation) return
    const lastPage = Math.max(1, Math.ceil(result.total / pageSize))
    if (page.value > lastPage) {
      page.value = lastPage
      await load()
      return
    }
    rows.value = result.items
    total.value = result.total
    counts.value = result.counts
  } catch (cause) {
    if (current !== generation || (cause as CatalogApiError).kind === 'cancelled') return
    error.value = cause as CatalogApiError
    rows.value = []
    total.value = 0
  } finally {
    if (current === generation) loading.value = false
  }
}

function applyFilters() {
  page.value = 1
  void load()
}

function formatMultiplier(value: string | null): string {
  return value === null ? '未知' : `${value}×`
}

function rankReason(row: GroupCatalogRow): string {
  const messages: Record<GroupCatalogRow['rank_state'], string> = {
    not_requested: '未按价格排序',
    reference_only: '公开参考价不参加报价排名',
    select_model: '先选择模型',
    purpose_unknown: '本地用途未知，不能比较',
    vendor_unknown: '厂商元数据缺失，不能跨厂商比较',
    quote_unknown: '没有同口径的当前核验报价',
    ranked: row.price_rank === null ? '排名未知' : `同厂商 / 同用途 / 同模型第 ${row.price_rank} 位`,
  }
  return messages[row.rank_state]
}

function quoteReason(state: GroupCatalogRow['quote_state']): string {
  const messages: Record<GroupCatalogRow['quote_state'], string> = {
    select_model: '选择模型后读取报价',
    model_not_linked: '此组没有该模型的明确关联',
    unknown: '没有当前报价',
    unverified: '报价尚未核验',
    stale: '报价已过期',
    incomparable: '货币或计费基准不可比',
    verified: '已核验',
    public_reference: '公开参考，不是账号报价',
  }
  return messages[state]
}

function collectSite(row: GroupCatalogRow) {
  if (row.site_id) emit('collect-site', row.site_id)
}

function openRow(row: GroupCatalogRow, event?: MouseEvent | KeyboardEvent) {
  if (event?.target instanceof Element && event.target.closest('a,button,summary,details,input,select')) return
  if (row.site_id && row.group_id) {
    emit('open-group', { siteId: row.site_id, groupId: row.group_id })
  } else if (row.record_kind === 'public_reference') {
    reference.value = row
  }
}

function openGroup(row: GroupCatalogRow) {
  if (row.site_id && row.group_id) emit('open-group', { siteId: row.site_id, groupId: row.group_id })
}

function closeReference() {
  reference.value = null
}

watch(() => [scope.value, sort.value], () => {
  page.value = 1
  void load()
})
watch(() => props.reloadToken, () => void load())
onMounted(() => void load())
onBeforeUnmount(() => controller?.abort())
</script>

<template>
  <section class="space-y-4" aria-labelledby="group-ranking-title">
    <div class="flex flex-wrap items-start justify-between gap-3">
      <div>
        <h2 id="group-ranking-title" class="text-lg font-semibold">站点分组排行</h2>
        <p class="mt-1 max-w-3xl text-sm text-muted-foreground">
          按真实站点、来源渠道和原组身份列出分组；不因模型关联缺失而省略分组。公开快照只读，核验报价与原始倍率分开。
        </p>
      </div>
      <Button variant="outline" :disabled="loading" @click="load">{{ loading ? '读取中…' : '重新读取' }}</Button>
    </div>

    <div class="flex flex-wrap gap-2" role="group" aria-label="按站点收录状态筛选分组">
      <Button
        v-for="item in scopes"
        :key="item.key"
        :variant="scope === item.key ? 'default' : 'outline'"
        :aria-pressed="scope === item.key"
        @click="scope = item.key"
      >{{ item.label }} · {{ counts[item.key] }}</Button>
      <span v-if="counts.unknown" class="self-center text-xs text-muted-foreground">
        未映射站点 {{ counts.unknown }} 组（仅显示在全部范围）
      </span>
    </div>

    <form class="grid gap-3 rounded-lg border p-3 md:grid-cols-4" @submit.prevent="applyFilters">
      <label class="space-y-1 text-sm">
        <span>站点、渠道、原组、别名或模型</span>
        <Input v-model="q" type="search" autocomplete="off" />
      </label>
      <label class="space-y-1 text-sm">
        <span>厂商（无元数据则未知）</span>
        <Input v-model="vendor" placeholder="输入已明确记录的厂商或 unknown" />
      </label>
      <label class="space-y-1 text-sm">
        <span>平台</span>
        <Input v-model="platform" placeholder="输入已记录的平台或 unknown" />
      </label>
      <label class="space-y-1 text-sm">
        <span>本地用途</span>
        <select v-model="categoryKey" class="flex h-10 w-full rounded-md border border-input bg-background px-3 py-2 text-sm">
          <option value="">全部用途</option>
          <option v-for="category in categories" :key="category" :value="category">{{ category }}</option>
        </select>
      </label>
      <label class="space-y-1 text-sm">
        <span>细标签</span>
        <select v-model="tagKey" class="flex h-10 w-full rounded-md border border-input bg-background px-3 py-2 text-sm">
          <option value="">全部标签</option>
          <option v-for="tag in tags" :key="tag.key" :value="tag.key">{{ tag.name }} · {{ tag.key }}</option>
        </select>
      </label>
      <label class="space-y-1 text-sm">
        <span>同模型价格 / 成员筛选</span>
        <Input v-model="modelKey" placeholder="model_key；公开参考可输入模型名" />
      </label>
      <label class="space-y-1 text-sm">
        <span>排序</span>
        <select v-model="sort" class="flex h-10 w-full rounded-md border border-input bg-background px-3 py-2 text-sm">
          <option value="group">按站点和分组</option>
          <option value="price">同厂商、用途、模型的已核验报价</option>
        </select>
      </label>
      <div class="flex items-end"><Button type="submit" :disabled="loading">应用筛选</Button></div>
    </form>

    <Alert>
      <AlertDescription>
        筛选只改变本页浏览，不改变规则匹配和执行范围。来源渠道 ID 是已导入的历史归属，不表示存在独立的当前凭据；未归属记录的账号、厂商或平台显示未知。真实下游稳定性证据未接入时不以试测或公开数据代替。
      </AlertDescription>
    </Alert>

    <p v-if="sort === 'price' && rows.some((row) => row.rank_state === 'vendor_unknown')" class="rounded-md border border-amber-300 bg-amber-50 p-3 text-sm text-amber-950" role="status">
      当前分组数据没有明确厂商字段，不能把未知厂商合并参与低价排名；已核验报价仍按模型单独展示，公开参考价保持分列。
    </p>
    <p v-if="error" class="rounded-md border border-destructive/40 p-3 text-sm text-destructive" role="alert">
      分组目录读取失败。请检查登录状态或重试。
    </p>
    <p v-else-if="!loading && rows.length === 0" class="rounded-md border p-6 text-center text-sm text-muted-foreground">
      {{ total === 0 ? '当前筛选没有分组。只有端点的来源不会生成分组。' : '没有符合筛选条件的分组。' }}
    </p>

    <div v-else class="overflow-x-auto rounded-lg border">
      <table class="w-full min-w-[1180px] text-left text-sm">
        <thead class="bg-muted/40 text-muted-foreground">
          <tr>
            <th scope="col" class="p-3">站点</th>
            <th scope="col" class="p-3">账号 / 来源渠道</th>
            <th scope="col" class="p-3">原始分组</th>
            <th scope="col" class="p-3">用途 / 标签</th>
            <th scope="col" class="p-3">模型成员 / 别名</th>
            <th scope="col" class="p-3">原组倍率</th>
            <th scope="col" class="p-3">按模型折算报价</th>
            <th scope="col" class="p-3">稳定性</th>
            <th scope="col" class="p-3">来源 / 详情</th>
          </tr>
        </thead>
        <tbody>
          <tr
            v-for="row in rows"
            :key="row.row_id"
            tabindex="0"
            :aria-label="`${row.site_name ?? '未映射站点'}，${row.group_name}，打开详情`"
            class="cursor-pointer border-t align-top focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-ring"
            @click="openRow(row, $event)"
            @keydown.enter.stop.prevent="openRow(row, $event)"
            @keydown.space.stop.prevent="openRow(row, $event)"
          >
            <td class="p-3">
              <div class="flex items-center gap-2">
                <SiteIcon v-if="row.site_id" :site-id="row.site_id" :name="row.site_name ?? '未知站点'" size-class="size-8" />
                <span v-else class="grid size-8 shrink-0 place-items-center rounded-md border bg-muted text-xs" aria-hidden="true">?</span>
                <span class="font-medium">{{ row.site_name ?? '未映射站点' }}</span>
              </div>
              <span class="mt-1 block text-xs text-muted-foreground">{{ row.collection_state === 'unknown' ? '收录状态未知' : row.collection_state === 'collected' ? '已收录' : '未收录' }}</span>
              <span class="block text-xs text-muted-foreground">当前接入 {{ row.authorization_state ?? '未知' }}</span>
              <Button v-if="row.collection_state === 'uncollected' && row.site_id" size="sm" variant="outline" class="mt-2" @click="collectSite(row)">收录站点</Button>
            </td>
            <td class="p-3">
              <template v-if="row.account_id">
                <span class="font-medium">{{ row.account_name ?? '历史来源渠道' }}</span>
                <span class="mt-1 block text-xs text-muted-foreground">{{ row.account_source }} · 渠道 #{{ row.channel_id }}</span>
                <span v-if="row.account_parent_id" class="block text-xs text-muted-foreground">父渠道 #{{ row.account_parent_id }}</span>
                <span class="block text-xs text-muted-foreground">来源余额比例 {{ row.account_balance_scale ?? '未知' }}（不代替核验报价）</span>
                <span class="block text-xs text-muted-foreground">归档状态：渠道 {{ row.source_channel_enabled === null ? '未知' : row.source_channel_enabled ? '启用' : '停用' }} · 分组 {{ row.source_group_available === null ? '未知' : row.source_group_available ? '可用' : '不可用' }}</span>
              </template>
              <span v-else class="text-muted-foreground">无账号归属</span>
              <span class="mt-1 block text-xs">平台：{{ row.platform ?? '未知' }}</span>
              <span class="block text-xs">厂商：{{ row.vendor ?? '未知' }}</span>
            </td>
            <td class="p-3">
              <span class="font-medium">{{ row.group_name }}</span>
              <span class="mt-1 block text-xs text-muted-foreground">稳定键 {{ row.upstream_key }}</span>
              <span v-if="row.group_id" class="block text-xs text-muted-foreground">组 ID {{ row.group_id }}</span>
              <span class="block text-xs text-muted-foreground">{{ row.listed_line_count }} 已上架 / {{ row.line_count }} 个持久模型关联</span>
            </td>
            <td class="p-3">
              <span>{{ row.category_key ?? '待判断' }}</span>
              <span v-for="tag in row.tag_keys" :key="tag" class="mt-1 block text-xs text-muted-foreground">{{ tag }}</span>
            </td>
            <td class="p-3">
              <template v-if="row.models.length">
                <span v-for="model in row.models" :key="`${model.line_id ?? ''}:${model.key ?? model.name}`" class="mb-1 block">
                  {{ model.name }}<span v-if="model.key && model.key !== model.name" class="text-xs text-muted-foreground"> · {{ model.key }}</span>
                </span>
                <span v-for="alias in row.aliases" :key="`alias:${alias}`" class="block text-xs text-muted-foreground">别名 / 来源键 {{ alias }}</span>
              </template>
              <span v-else class="text-muted-foreground">没有明确模型关联</span>
            </td>
            <td class="p-3 tabular-nums">
              {{ formatMultiplier(row.raw_multiplier) }}
              <span class="mt-1 block text-xs text-muted-foreground">原组值 / 公开参考；缺失不从模型报价推算</span>
            </td>
            <td class="p-3 tabular-nums">
              <template v-if="row.quote_state === 'verified'">
                <strong class="text-primary">{{ formatMultiplier(row.effective_multiplier) }}</strong>
                <span class="mt-1 block text-xs text-muted-foreground">模型 {{ row.quote_model_name }} · 标称倍率 {{ formatMultiplier(row.nominal_multiplier) }}</span>
                <span class="block text-xs text-muted-foreground">{{ row.currency }} / {{ row.billing_unit }} · {{ row.checked_at }}</span>
              </template>
              <span v-else class="text-muted-foreground">{{ quoteReason(row.quote_state) }}</span>
              <span v-if="sort === 'price'" class="mt-1 block text-xs text-muted-foreground">{{ rankReason(row) }}</span>
            </td>
            <td class="p-3">
              <span class="text-muted-foreground">未知</span>
              <span class="mt-1 block text-xs text-muted-foreground">缺少可归属、及时的真实下游请求样本</span>
            </td>
            <td class="p-3">
              <details v-if="row.source_references.length">
                <summary class="cursor-pointer">{{ row.source_references.length }} 条来源记录</summary>
                <ul class="mt-2 space-y-2 text-xs">
                  <li v-for="source in row.source_references" :key="`${source.source}/${source.stable_id}/${source.snapshot_id}`" class="border-l pl-2">
                    <span class="block">{{ source.source }} · {{ source.stable_id }}</span>
                    <span v-if="source.source_revision || source.channel_id" class="block">{{ source.source_revision ? '修订 ' + source.source_revision : '' }}{{ source.channel_id ? ' · 渠道 ' + source.channel_id + ' / 组 ' + source.group_id : '' }}</span>
                    <span class="block">采集时间 {{ source.captured_at }} · {{ source.review_required ? '待核对' : '已保存快照' }}</span>
                    <span class="block">公开原值 {{ formatMultiplier(source.raw_multiplier) }}（参考价，不参与账号报价排名）</span>
                    <a v-if="source.url" :href="source.url" target="_blank" rel="noreferrer" class="text-primary underline">查看来源</a>
                  </li>
                </ul>
              </details>
              <Button v-if="row.site_id && row.group_id" size="sm" variant="outline" class="mt-2" @click="openGroup(row)">打开此站点 / 分组</Button>
              <Button v-else-if="row.record_kind === 'public_reference'" size="sm" variant="outline" class="mt-2" @click="reference = row">查看公开分组详情</Button>
              <span v-else class="block text-xs text-muted-foreground">来源组未映射到站点分组</span>
            </td>
          </tr>
        </tbody>
      </table>
    </div>

    <div class="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
      <span>本页 {{ rows.length }} 组 / 当前范围 {{ total }} 组；筛选后计数在分页前计算。</span>
      <div class="flex gap-2">
        <Button variant="outline" size="sm" :disabled="loading || page <= 1" @click="page -= 1; load()">上一页</Button>
        <Button variant="outline" size="sm" :disabled="loading || page * pageSize >= total" @click="page += 1; load()">下一页</Button>
      </div>
    </div>

    <Dialog :open="reference !== null" @update:open="(open) => { if (!open) closeReference() }">
      <DialogContent class="max-h-[85dvh] overflow-y-auto">
        <DialogTitle>公开分组参考</DialogTitle>
        <DialogDescription>公开快照仅作来源参考；查看或收录都不会创建账号、授权、试测或下游绑定。</DialogDescription>
        <div v-if="reference" class="space-y-3 text-sm">
          <p class="font-medium">{{ reference.site_name }} · {{ reference.group_name }}</p>
          <p>上游稳定键：{{ reference.upstream_key }}</p>
          <p>公开原组倍率：{{ formatMultiplier(reference.raw_multiplier) }}</p>
          <p>成员：{{ reference.models.length ? reference.models.map((model) => model.name).join('、') : '未公开 / 无明确关联' }}</p>
          <ul class="space-y-2">
            <li v-for="source in reference.source_references" :key="`${source.source}/${source.stable_id}/${source.snapshot_id}`" class="border-t pt-2">
              {{ source.source }} · {{ source.stable_id }} · {{ source.captured_at }} · {{ source.review_required ? '待核对' : '来源快照' }}
              <span v-if="source.source_revision || source.channel_id" class="block text-xs">{{ source.source_revision ? '修订 ' + source.source_revision : '' }}{{ source.channel_id ? ' · 渠道 ' + source.channel_id + ' / 组 ' + source.group_id : '' }}</span>
              <a v-if="source.url" :href="source.url" target="_blank" rel="noreferrer" class="ml-2 text-primary underline">来源链接</a>
            </li>
          </ul>
          <DialogClose as-child><Button variant="outline" @click="closeReference">关闭</Button></DialogClose>
        </div>
      </DialogContent>
    </Dialog>
  </section>
</template>
