<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import {
  fetchGroupRanking,
  type CatalogApiError,
  type CollectionState,
  type GroupRankRow,
} from '@/api/catalog'

defineProps<{ categories: string[] }>()
const emit = defineEmits<{ 'open-site': [siteId: string] }>()
const scopes = [
  { key: 'all', label: '全部分组' },
  { key: 'collected', label: '已收录分组' },
  { key: 'uncollected', label: '未收录分组' },
] as const
type Scope = (typeof scopes)[number]['key']

const scope = ref<Scope>('all')
const q = ref('')
const modelKey = ref('')
const categoryKey = ref('')
const page = ref(1)
const pageSize = 25
const rows = ref<GroupRankRow[]>([])
const total = ref(0)
const counts = ref<Record<Scope, number>>({ all: 0, collected: 0, uncollected: 0 })
const loading = ref(false)
const error = ref<CatalogApiError | null>(null)
let generation = 0

async function load() {
  const current = ++generation
  loading.value = true
  error.value = null
  try {
    const [result, all, collected, uncollected] = await Promise.all([
      fetchGroupRanking({ scope: scope.value, q: q.value.trim(), model_key: modelKey.value.trim(), category_key: categoryKey.value.trim(), page: page.value, limit: pageSize }),
      ...scopes.map(({ key }) => fetchGroupRanking({ scope: key, page: 1, limit: 1 })),
    ])
    if (current !== generation) return
    rows.value = result.items
    total.value = result.total
    counts.value = { all: all.total, collected: collected.total, uncollected: uncollected.total }
  } catch (cause) {
    if (current !== generation) return
    error.value = cause as CatalogApiError
    rows.value = []
    total.value = 0
  } finally {
    if (current === generation) loading.value = false
  }
}

function formatMultiplier(value: string | null): string {
  return value === null ? '未知' : `${value}×`
}

onMounted(() => void load())
</script>

<template>
  <section class="space-y-4" aria-labelledby="group-ranking-title">
    <div class="flex flex-wrap items-start justify-between gap-3">
      <div>
        <h2 id="group-ranking-title" class="text-lg font-semibold">站点分组排行</h2>
        <p class="mt-1 max-w-3xl text-sm text-muted-foreground">
          每行是目录中一个站点与上游分组。指定模型后显示当前已核验目录报价；厂商身份未持久化，因此不跨厂商排序。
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
        @click="scope = item.key; page = 1; load()"
      >{{ item.label }} · {{ counts[item.key] }}</Button>
    </div>

    <form class="grid gap-3 rounded-lg border p-3 md:grid-cols-4" @submit.prevent="page = 1; load()">
      <label class="space-y-1 text-sm">
        <span>搜索站点、分组或模型</span>
        <Input v-model="q" type="search" autocomplete="off" />
      </label>
      <label class="space-y-1 text-sm">
        <span>本地用途键</span>
        <select v-model="categoryKey" class="flex h-10 w-full rounded-md border border-input bg-background px-3 py-2 text-sm">
          <option value="">全部用途</option>
          <option v-for="category in categories" :key="category" :value="category">{{ category }}</option>
        </select>
      </label>
      <label class="space-y-1 text-sm">
        <span>查看该模型报价</span>
        <Input v-model="modelKey" placeholder="输入稳定 model_key" />
      </label>
      <div class="flex items-end"><Button type="submit" :disabled="loading">应用筛选</Button></div>
    </form>

    <div class="rounded-md border border-amber-300 bg-amber-50 p-3 text-sm text-amber-950">
      账号、厂商和平台身份当前没有被目录持久化；本页不会推断或合并它们。未收录来源快照不作为已核验账号报价。筛选只影响浏览，不改变已保存规则或执行范围。
    </div>

    <p v-if="error" class="rounded-md border border-destructive/40 p-3 text-sm text-destructive" role="alert">
      分组排行读取失败。请检查登录状态或重试。
    </p>
    <p v-else-if="!loading && rows.length === 0" class="rounded-md border p-6 text-center text-sm text-muted-foreground">
      {{ total === 0 ? '当前范围没有已持久化的分组。公开快照不会自动变成账号或可执行渠道。' : '没有符合筛选条件的分组。' }}
    </p>

    <div v-else class="overflow-x-auto rounded-lg border">
      <table class="w-full min-w-[760px] text-left text-sm">
        <thead class="bg-muted/40 text-muted-foreground">
          <tr>
            <th scope="col" class="p-3">站点 / 身份</th>
            <th scope="col" class="p-3">上游分组</th>
            <th scope="col" class="p-3">本地用途</th>
            <th scope="col" class="p-3">模型成员</th>
            <th scope="col" class="p-3">该模型已核验目录报价</th>
            <th scope="col" class="p-3">详情</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="item in rows" :key="`${item.site_id}:${item.group_id}`" class="border-t align-top">
            <td class="p-3">
              <span class="font-medium">{{ item.site_name }}</span>
              <span class="mt-1 block text-xs text-muted-foreground">{{ item.collection_state === 'collected' ? '已收录' : '未收录' }} · 授权 {{ item.authorization_state }}</span>
              <span class="block text-xs text-muted-foreground">账号身份未建模</span>
            </td>
            <td class="p-3">
              <span class="font-medium">{{ item.group_name }}</span>
              <span class="mt-1 block text-xs text-muted-foreground">上游键 {{ item.upstream_key }}</span>
              <span class="block text-xs text-muted-foreground">{{ item.vendor ?? '厂商未知' }} / {{ item.platform ?? '平台未知' }}</span>
            </td>
            <td class="p-3">{{ item.category_key ?? '待判断' }}</td>
            <td class="p-3">{{ item.listed_line_count }} 已上架 / {{ item.line_count }} 条成员</td>
            <td class="p-3">
              <template v-if="item.quote_state === 'verified_unranked'">
                <strong class="text-primary">{{ formatMultiplier(item.effective_multiplier) }}</strong>
                <span class="mt-1 block text-xs text-muted-foreground">已核验报价，尚未跨厂商排名 · 原始 {{ formatMultiplier(item.nominal_multiplier) }} · {{ item.quote_model_name }} · {{ item.currency }} / {{ item.billing_unit }}</span>
                <span class="block text-xs text-muted-foreground">核验 {{ item.checked_at }}</span>
              </template>
              <span v-else class="text-muted-foreground">{{ item.quote_state === 'select_model' ? '选择模型后显示报价' : '未知 / 不参与排名' }}</span>
            </td>
            <td class="p-3"><Button variant="outline" size="sm" @click="emit('open-site', item.site_id)">打开站点分组</Button></td>
          </tr>
        </tbody>
      </table>
    </div>
    <div class="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
      <span>显示 {{ rows.length }} 条 / 当前筛选共 {{ total }} 组 · 第 {{ page }} 页。读取仅供浏览；不会发起试测、建令牌、绑定或下游写入。</span>
      <div class="flex gap-2">
        <Button variant="outline" size="sm" :disabled="loading || page <= 1" @click="page -= 1; load()">上一页</Button>
        <Button variant="outline" size="sm" :disabled="loading || page * pageSize >= total" @click="page += 1; load()">下一页</Button>
      </div>
    </div>
  </section>
</template>
