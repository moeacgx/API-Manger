<script setup lang="ts">
import { computed, onBeforeUnmount, ref } from 'vue'
import {
  ChevronLeft,
  ChevronRight,
  LoaderCircle,
  Search,
  TriangleAlert,
} from '@lucide/vue'
import {
  CatalogApiError,
  fetchLines,
  type LineItem,
  type PageResult,
} from '@/api/catalog'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { describeCatalogError, isRetryable } from '@/lib/catalog-error'
import { formatMultiplier } from '@/lib/catalog-format'

// 从真实目录检索线路：只使用服务端返回的 line_id / group_id，
// 不让人手输内部 ID，也不把名称当成身份。

const props = defineProps<{
  /** 仅测试注入；生产使用同源目录客户端。 */
  search?: typeof fetchLines
  selected: string[]
}>()

const emit = defineEmits<{ pick: [line: LineItem] }>()

const PAGE_SIZE = 6

const query = ref('')
const page = ref(1)
const phase = ref<'idle' | 'loading' | 'ready' | 'error'>('idle')
const result = ref<PageResult<LineItem> | null>(null)
const error = ref<unknown>(null)

let controller: AbortController | null = null
let seq = 0

const totalPages = computed(() => {
  const value = result.value
  if (!value) return 1
  return Math.max(1, Math.ceil(value.total / Math.max(value.limit, 1)))
})

function isSelected(line: LineItem): boolean {
  return props.selected.includes(line.id)
}

async function run(nextPage = 1) {
  const client = props.search ?? fetchLines
  controller?.abort()
  controller = new AbortController()
  const id = ++seq
  page.value = nextPage
  phase.value = 'loading'
  error.value = null
  try {
    const value = await client(
      {
        q: query.value.trim() || undefined,
        page: nextPage,
        limit: PAGE_SIZE,
        sort: 'name',
      },
      { signal: controller.signal },
    )
    if (id !== seq) return
    result.value = value
    phase.value = 'ready'
  } catch (cause) {
    if (id !== seq) return
    if (cause instanceof CatalogApiError && cause.kind === 'cancelled') {
      phase.value = result.value ? 'ready' : 'idle'
      return
    }
    error.value = cause
    phase.value = 'error'
  }
}

function errorCopy() {
  return describeCatalogError(error.value)
}

function multiplierOf(line: LineItem): string | null {
  return formatMultiplier(line.quote.effective_multiplier)
}

onBeforeUnmount(() => {
  seq += 1
  controller?.abort()
})
</script>

<template>
  <div class="space-y-3 rounded-lg border bg-muted/30 p-3">
    <form class="flex flex-wrap items-end gap-2" @submit.prevent="run(1)">
      <div class="min-w-0 flex-1">
        <Label for="quality-line-query">从目录检索线路</Label>
        <Input
          id="quality-line-query"
          v-model="query"
          placeholder="站点、分组或模型名称"
          autocomplete="off"
        />
      </div>
      <Button type="submit" variant="outline" :disabled="phase === 'loading'">
        <Search aria-hidden="true" />
        搜索
      </Button>
    </form>

    <div
      v-if="phase === 'loading'"
      role="status"
      class="flex items-center gap-2 text-sm text-muted-foreground"
    >
      <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
      正在检索目录…
    </div>

    <Alert v-else-if="phase === 'error'" variant="destructive">
      <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
      <div class="grid gap-1">
        <AlertTitle>{{ errorCopy().title }}</AlertTitle>
        <AlertDescription>{{ errorCopy().detail }}</AlertDescription>
        <div v-if="isRetryable(error)" class="mt-2">
          <Button variant="outline" size="sm" @click="run(page)">重试</Button>
        </div>
      </div>
    </Alert>

    <p v-else-if="phase === 'idle'" class="text-xs text-muted-foreground">
      输入关键词后检索；只有目录里存在的线路才能加入方案。
    </p>

    <template v-else-if="result">
      <p class="text-xs text-muted-foreground">
        共 {{ result.total }} 条匹配 · 第 {{ result.page }} / {{ totalPages }} 页
      </p>

      <ul v-if="result.items.length > 0" class="divide-y rounded-md border bg-card">
        <li
          v-for="line in result.items"
          :key="line.id"
          class="flex flex-wrap items-start justify-between gap-2 p-3"
        >
          <div class="min-w-0">
            <p class="truncate text-sm font-medium">{{ line.model_name }}</p>
            <p class="font-mono text-xs break-all text-muted-foreground">{{ line.model_key }}</p>
            <p class="mt-0.5 text-xs text-muted-foreground">
              {{ line.site_name }} / {{ line.group_name }}
              · {{ line.listed ? '目录已上架' : '目录未上架' }}
              <template v-if="multiplierOf(line)"> · 折算 {{ multiplierOf(line) }}</template>
              <template v-else> · 报价未验证</template>
            </p>
          </div>
          <Button
            variant="outline"
            size="sm"
            :disabled="isSelected(line)"
            @click="emit('pick', line)"
          >
            {{ isSelected(line) ? '已加入' : '加入方案' }}
          </Button>
        </li>
      </ul>

      <p v-else class="rounded-md border border-dashed p-3 text-sm text-muted-foreground">
        没有匹配的线路；换一个关键词再试。
      </p>

      <div class="flex items-center justify-between gap-2">
        <Button
          variant="ghost"
          size="sm"
          :disabled="result.page <= 1"
          @click="run(result.page - 1)"
        >
          <ChevronLeft aria-hidden="true" />
          上一页
        </Button>
        <Button
          variant="ghost"
          size="sm"
          :disabled="result.page >= totalPages"
          @click="run(result.page + 1)"
        >
          下一页
          <ChevronRight aria-hidden="true" />
        </Button>
      </div>
    </template>
  </div>
</template>
