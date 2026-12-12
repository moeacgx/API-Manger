<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { ChevronDown, LoaderCircle, Search, X } from '@lucide/vue'
import { fetchSites, type PageResult, type SiteSummary } from '@/api/catalog'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import type { EvidenceSiteProjection } from '@/lib/quality-card'

// 紧凑渠道下拉：只允许选择服务端返回的实际站点 ID。
// - 已加载证据里的渠道（投影）立刻可选，不必等网络。
// - 打开或搜索时按需读同源 catalog 站点接口，覆盖任意渠道；支持分页。
// - 未选择即“全部渠道”；选择后仍需主筛选条的“应用筛选”才提交。
// - 选项默认读名称；只有重名时才并排显示精确 ID 以便区分。选择与提交始终使用 ID。

const props = defineProps<{
  modelValue: string | null
  /** 来自当前已加载证据的渠道投影。 */
  projection: EvidenceSiteProjection[]
  /** 仅测试注入；生产使用同源 catalog 客户端。 */
  listSites?: typeof fetchSites
}>()

const emit = defineEmits<{ 'update:modelValue': [value: string | null] }>()

const LIMIT = 20

const open = ref(false)
const query = ref('')
const catalogItems = ref<SiteSummary[]>([])
const total = ref(0)
const page = ref(0)
const loading = ref(false)
const error = ref<unknown>(null)
const searched = ref(false)

let seq = 0

const fetcher = computed<typeof fetchSites>(() => props.listSites ?? fetchSites)

const options = computed(() => {
  const merged = new Map<string, { id: string; name: string }>()
  for (const site of props.projection) {
    merged.set(site.siteId, { id: site.siteId, name: site.siteName })
  }
  for (const site of catalogItems.value) {
    if (!merged.has(site.id)) merged.set(site.id, { id: site.id, name: site.name })
  }
  return [...merged.values()]
})

const selectedName = computed(() => {
  if (!props.modelValue) return null
  return options.value.find((option) => option.id === props.modelValue)?.name ?? null
})

/** 名称重复的渠道：需要把精确 ID 一并显示出来才能区分。 */
const duplicateNames = computed(() => {
  const counts = new Map<string, number>()
  for (const option of options.value) {
    counts.set(option.name, (counts.get(option.name) ?? 0) + 1)
  }
  return new Set([...counts.entries()].filter(([, n]) => n > 1).map(([name]) => name))
})

function isDuplicate(name: string): boolean {
  return duplicateNames.value.has(name)
}

const buttonLabel = computed(() => {
  if (!props.modelValue) return '全部渠道'
  const name = selectedName.value
  if (!name) return `渠道 ${props.modelValue}`
  return isDuplicate(name) ? `${name} · ${props.modelValue}` : name
})

const hasMore = computed(
  () => catalogItems.value.length > 0 && catalogItems.value.length < total.value,
)

async function load(reset: boolean) {
  const current = ++seq
  loading.value = true
  error.value = null
  const nextPage = reset ? 1 : page.value + 1
  try {
    const result: PageResult<SiteSummary> = await fetcher.value({
      q: query.value.trim() || undefined,
      page: nextPage,
      limit: LIMIT,
    })
    if (current !== seq) return
    page.value = nextPage
    total.value = Number.isFinite(result.total) ? result.total : 0
    catalogItems.value = reset
      ? result.items
      : [
          ...catalogItems.value,
          ...result.items.filter(
            (item) => !catalogItems.value.some((existing) => existing.id === item.id),
          ),
        ]
    searched.value = true
  } catch (failure) {
    if (current !== seq) return
    error.value = failure
  } finally {
    if (current === seq) loading.value = false
  }
}

function openPanel() {
  open.value = true
  if (!searched.value && !loading.value) void load(true)
}

function closePanel() {
  open.value = false
}

function toggle() {
  if (open.value) closePanel()
  else openPanel()
}

function search() {
  void load(true)
}

function loadMore() {
  if (loading.value || !hasMore.value) return
  void load(false)
}

function choose(value: string | null) {
  emit('update:modelValue', value)
  closePanel()
}

function onKeydown(event: KeyboardEvent) {
  if (event.key === 'Escape') closePanel()
}

// 已选渠道来自外部筛选状态时，保持按钮标签可见；不发起新的网络请求。
watch(
  () => props.modelValue,
  () => {
    error.value = null
  },
)
</script>

<template>
  <div class="relative grid gap-0.5" @keydown="onKeydown">
    <span class="text-[10px] text-muted-foreground">渠道</span>
    <button
      type="button"
      class="flex h-8 w-[13.5rem] items-center justify-between gap-2 rounded-md border border-input bg-card px-2.5 text-left text-xs font-medium transition-colors hover:bg-accent focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
      data-testid="channel-filter-trigger"
      aria-haspopup="listbox"
      :aria-expanded="open"
      @click="toggle"
    >
      <span class="min-w-0 truncate">{{ buttonLabel }}</span>
      <ChevronDown class="size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
    </button>

    <div
      v-if="open"
      class="absolute top-full left-0 z-20 mt-1 w-[19rem] max-w-[min(92vw,19rem)] rounded-lg border bg-card p-2 shadow-lg"
      data-testid="channel-filter-panel"
    >
      <div class="flex items-center gap-1.5">
        <Input
          v-model="query"
          type="search"
          class="h-8 min-h-8 flex-1 px-2 py-0 text-xs"
          placeholder="搜索渠道名称"
          aria-label="搜索渠道"
          data-testid="channel-filter-search"
          @keydown.enter.prevent="search"
        />
        <Button
          variant="outline"
          size="sm"
          class="min-h-8 px-2"
          data-testid="channel-filter-search-submit"
          @click="search"
        >
          <Search aria-hidden="true" />
          <span class="sr-only">搜索</span>
        </Button>
        <Button
          variant="ghost"
          size="sm"
          class="min-h-8 px-2"
          data-testid="channel-filter-close"
          @click="closePanel"
        >
          <X aria-hidden="true" />
          <span class="sr-only">关闭渠道选择</span>
        </Button>
      </div>

      <ul class="mt-2 max-h-64 space-y-0.5 overflow-y-auto" role="listbox" aria-label="渠道">
        <li>
          <button
            type="button"
            role="option"
            class="flex w-full items-center justify-between rounded px-2 py-1.5 text-left text-xs hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring"
            :aria-selected="modelValue === null"
            data-testid="channel-option-all"
            @click="choose(null)"
          >
            <span>全部渠道</span>
            <span v-if="modelValue === null" class="text-[10px] text-muted-foreground">当前</span>
          </button>
        </li>
        <li v-for="option in options" :key="option.id">
          <button
            type="button"
            role="option"
            class="flex w-full items-center justify-between gap-2 rounded px-2 py-1.5 text-left text-xs hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring"
            :aria-selected="modelValue === option.id"
            :data-testid="`channel-option-${option.id}`"
            @click="choose(option.id)"
          >
            <span class="min-w-0 truncate">{{ option.name }}</span>
            <span
              v-if="isDuplicate(option.name)"
              class="shrink-0 font-mono text-[10px] text-muted-foreground"
              data-testid="channel-option-id"
            >
              {{ option.id }}
            </span>
          </button>
        </li>
      </ul>

      <p v-if="options.length === 0 && !loading" class="px-2 py-2 text-[11px] text-muted-foreground">
        没有匹配的渠道，换个关键词试试。
      </p>

      <p v-if="loading" class="flex items-center gap-1.5 px-2 py-1.5 text-[11px] text-muted-foreground">
        <LoaderCircle class="size-3.5 animate-spin motion-reduce:animate-none" aria-hidden="true" />
        正在读取渠道…
      </p>

      <p v-if="error" class="px-2 py-1.5 text-[11px] text-danger" data-testid="channel-filter-error">
        渠道列表读取失败，仍可选已加载的渠道。
        <Button variant="ghost" size="sm" class="ml-1 min-h-7 px-1.5 text-[11px]" @click="search">
          重试
        </Button>
      </p>

      <div v-if="hasMore" class="mt-1 flex justify-center">
        <Button
          variant="ghost"
          size="sm"
          class="min-h-7 px-2 text-[11px]"
          data-testid="channel-filter-more"
          :disabled="loading"
          @click="loadMore"
        >
          加载更多渠道
        </Button>
      </div>

    </div>
  </div>
</template>
