<script setup lang="ts">
import { computed } from 'vue'
import { Filter, FlaskConical, LoaderCircle, PackageCheck, PackageX, TriangleAlert } from '@lucide/vue'
import type { LineItem, TagItem } from '@/api/catalog'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import type { ListState } from '@/composables/useCatalog'
import { describeCatalogError, isRetryable } from '@/lib/catalog-error'
import {
  formatTimestamp,
  lineRowKey,
  listingStatus,
  quoteStatus,
  rankLines,
} from '@/lib/catalog-format'
import QuoteDisplay from './QuoteDisplay.vue'
import StatusBadge from './StatusBadge.vue'

const props = defineProps<{
  state: ListState<LineItem>
  tags: TagItem[]
  hasFilters: boolean
  busy?: boolean
}>()

const emit = defineEmits<{
  'open-site': [id: string]
  'focus-model': [key: string]
  /** 手动加入试测：把整条线路交给入库页的资格检查入口。 */
  'manual-intake': [line: LineItem]
  'clear-filters': []
  retry: []
}>()

const ranked = computed(() => rankLines(props.state.items))
const tagNames = computed(() => new Map(props.tags.map((tag) => [tag.key, tag.name])))

function tagLabel(key: string): string {
  return tagNames.value.get(key) ?? key
}

function visibleTags(keys: readonly string[]): { shown: string[]; rest: number } {
  return { shown: keys.slice(0, 2), rest: Math.max(0, keys.length - 2) }
}

function errorCopy() {
  return describeCatalogError(props.state.error)
}
</script>

<template>
  <div :aria-busy="state.phase === 'loading'" class="space-y-4">
    <p v-if="state.phase === 'needs_token'" class="rounded-lg border bg-card p-4 text-sm">
      载入管理员访问令牌后，这里显示同源后端返回的模型线路。
    </p>

    <div
      v-else-if="state.phase === 'loading'"
      role="status"
      class="flex items-center gap-2 rounded-lg border bg-card p-4 text-sm text-muted-foreground"
    >
      <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
      正在载入模型线路…
    </div>

    <Alert v-else-if="state.phase === 'error'" variant="destructive">
      <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
      <div class="grid gap-1">
        <AlertTitle>{{ errorCopy().title }}</AlertTitle>
        <AlertDescription>{{ errorCopy().detail }}</AlertDescription>
        <div v-if="isRetryable(state.error)">
          <Button variant="outline" size="sm" class="mt-2" @click="emit('retry')">重试</Button>
        </div>
      </div>
    </Alert>

    <div
      v-else-if="ranked.length === 0"
      class="rounded-lg border border-dashed bg-card p-8 text-center"
    >
      <p class="font-medium text-foreground">没有符合条件的模型线路</p>
      <p class="mx-auto mt-1 max-w-prose text-sm text-muted-foreground">
        {{ hasFilters ? '当前搜索或筛选没有命中记录。' : '目录里还没有模型线路；先收录站点后才会出现。' }}
      </p>
      <Button v-if="hasFilters" variant="outline" class="mt-4" @click="emit('clear-filters')">
        清除筛选
      </Button>
    </div>

    <div v-else class="overflow-x-auto rounded-lg border bg-card">
      <table class="w-full min-w-[56rem] border-collapse text-sm">
        <caption class="sr-only">
          模型线路对比：先按折算倍率从低到高排列；待核对、过期或无可比口径的线路排在最后，不参与最低价比较。
        </caption>
        <thead>
          <tr class="border-b bg-muted/60 text-left text-xs text-muted-foreground">
            <th scope="col" class="px-4 py-3 font-medium">模型</th>
            <th scope="col" class="px-4 py-3 font-medium">站点与分组</th>
            <th scope="col" class="px-4 py-3 font-medium">用途</th>
            <th scope="col" class="px-4 py-3 font-medium">标签</th>
            <th scope="col" class="px-4 py-3 font-medium">上架</th>
            <th scope="col" aria-sort="ascending" class="px-4 py-3 font-medium">折算倍率</th>
            <th scope="col" class="px-4 py-3 font-medium">报价状态</th>
            <th scope="col" class="px-4 py-3 font-medium">检查时间</th>
            <th scope="col" class="px-4 py-3 text-right font-medium">试测</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="line in ranked" :key="lineRowKey(line)" class="border-b align-top last:border-b-0">
            <td class="px-4 py-3">
              <div class="flex items-start gap-2">
                <div class="min-w-0">
                  <p class="font-medium text-foreground">{{ line.model_name }}</p>
                  <p class="font-mono text-xs break-all text-muted-foreground">{{ line.model_key }}</p>
                </div>
                <button
                  type="button"
                  class="mt-0.5 grid size-8 shrink-0 place-items-center rounded-md text-muted-foreground hover:bg-accent hover:text-accent-foreground"
                  :aria-label="`只看模型 ${line.model_name} 的全部线路`"
                  :title="`只看 ${line.model_name} 的全部线路`"
                  @click="emit('focus-model', line.model_key)"
                >
                  <Filter class="size-4" aria-hidden="true" />
                </button>
              </div>
            </td>
            <td class="px-4 py-3">
              <button
                type="button"
                class="text-left font-medium text-foreground underline-offset-4 hover:underline"
                @click="emit('open-site', line.site_id)"
              >
                {{ line.site_name }}
              </button>
              <p class="text-xs text-muted-foreground">{{ line.group_name }}</p>
            </td>
            <td class="px-4 py-3">
              <code v-if="line.category_key" class="text-xs">{{ line.category_key }}</code>
              <span v-else class="text-xs text-muted-foreground">待判断</span>
            </td>
            <td class="px-4 py-3">
              <div v-if="line.confirmed_tag_keys.length" class="flex flex-wrap gap-1">
                <span
                  v-for="key in visibleTags(line.confirmed_tag_keys).shown"
                  :key="key"
                  class="rounded border border-border bg-muted px-1.5 py-0.5 text-xs"
                >
                  {{ tagLabel(key) }}
                </span>
                <span
                  v-if="visibleTags(line.confirmed_tag_keys).rest > 0"
                  class="rounded border border-border bg-muted px-1.5 py-0.5 text-xs text-muted-foreground"
                >
                  +{{ visibleTags(line.confirmed_tag_keys).rest }}
                </span>
              </div>
              <span v-else class="text-xs text-muted-foreground">未确认</span>
            </td>
            <td class="px-4 py-3">
              <StatusBadge
                :tone="listingStatus(line.listed).tone"
                :icon="line.listed ? PackageCheck : PackageX"
              >
                {{ listingStatus(line.listed).text }}
              </StatusBadge>
            </td>
            <td class="px-4 py-3">
              <QuoteDisplay :quote="line.quote" compact />
            </td>
            <td class="px-4 py-3">
              <StatusBadge :tone="quoteStatus(line.quote.state).tone">
                {{ quoteStatus(line.quote.state).text }}
              </StatusBadge>
            </td>
            <td class="px-4 py-3 text-xs text-muted-foreground">
              {{ formatTimestamp(line.quote.checked_at) }}
            </td>
            <td class="px-4 py-3">
              <!-- 手动入口与规则试测走同一个后端资格检查；这里不推算资格。 -->
              <button
                type="button"
                class="ml-auto flex min-h-9 items-center gap-1.5 rounded-md px-2 text-sm font-medium text-foreground hover:bg-accent hover:text-accent-foreground"
                :aria-label="`把 ${line.model_name} 手动加入试测`"
                @click="emit('manual-intake', line)"
              >
                <FlaskConical class="size-4" aria-hidden="true" />
                加入试测
              </button>
            </td>
          </tr>
        </tbody>
      </table>
    </div>
  </div>
</template>
