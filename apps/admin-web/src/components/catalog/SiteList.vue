<script setup lang="ts">
import { Database, Globe, LoaderCircle, Plus, ShieldCheck, ShieldOff, TriangleAlert } from '@lucide/vue'
import type { SiteSummary } from '@/api/catalog'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import type { CatalogTab, ListState } from '@/composables/useCatalog'
import { describeCatalogError, isRetryable } from '@/lib/catalog-error'
import { authorizationStatus, collectionStatus } from '@/lib/catalog-format'
import StatusBadge from './StatusBadge.vue'

const props = defineProps<{
  state: ListState<SiteSummary>
  tab: Extract<CatalogTab, 'collected' | 'uncollected'>
  hasFilters: boolean
  busy?: boolean
  collectingId?: string | null
}>()

const emit = defineEmits<{
  open: [id: string]
  collect: [id: string]
  'add-site': []
  'clear-filters': []
  retry: []
}>()

function hostnameOf(url: string): string {
  try {
    return new URL(url).hostname
  } catch {
    return url
  }
}

function initialOf(name: string): string {
  return name.trim().charAt(0).toUpperCase() || '?'
}

function errorCopy() {
  return describeCatalogError(props.state.error)
}
</script>

<template>
  <div :aria-busy="state.phase === 'loading'" class="space-y-4">
    <p v-if="state.phase === 'needs_token'" class="rounded-lg border bg-card p-4 text-sm">
      载入管理员访问令牌后，这里显示同源后端返回的站点。
    </p>

    <div
      v-else-if="state.phase === 'loading'"
      role="status"
      class="flex items-center gap-2 rounded-lg border bg-card p-4 text-sm text-muted-foreground"
    >
      <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
      {{ tab === 'collected' ? '正在载入已收录站点…' : '正在载入未收录站点…' }}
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
      v-else-if="state.items.length === 0"
      class="rounded-lg border border-dashed bg-card p-8 text-center"
    >
      <p class="font-medium text-foreground">
        {{ tab === 'collected' ? '还没有已收录站点' : '还没有发现未收录站点' }}
      </p>
      <p class="mx-auto mt-1 max-w-prose text-sm text-muted-foreground">
        {{
          hasFilters
            ? '当前搜索没有命中记录，可以换个关键词或清除筛选。'
            : tab === 'collected'
              ? '添加站点后，它会出现在这里；收录不代表已授权接入。'
              : '公开发现或手动录入的候选站点会出现在这里，收录前不会进入试测或下游。'
        }}
      </p>
      <div class="mt-4 flex flex-wrap justify-center gap-2">
        <Button variant="outline" @click="emit('add-site')">
          <Plus aria-hidden="true" />
          添加站点
        </Button>
        <Button v-if="hasFilters" variant="ghost" @click="emit('clear-filters')">清除筛选</Button>
      </div>
    </div>

    <template v-else>
      <ul class="divide-y rounded-lg border bg-card">
        <li v-for="site in state.items" :key="site.id" class="p-4">
          <div class="flex flex-wrap items-start justify-between gap-3">
            <div class="flex min-w-0 items-start gap-3">
              <span
                class="grid size-10 shrink-0 place-items-center rounded-md border bg-muted text-sm font-semibold text-foreground"
                aria-hidden="true"
              >
                {{ initialOf(site.name) }}
              </span>
              <div class="min-w-0">
                <p class="font-medium text-foreground">{{ site.name }}</p>
                <p class="break-all text-xs text-muted-foreground">
                  {{ hostnameOf(site.entry_url) }} · {{ site.group_count }} 个分组
                </p>
                <div class="mt-2 flex flex-wrap gap-2">
                  <StatusBadge
                    :tone="collectionStatus(site.collection_state).tone"
                    :icon="site.collection_state === 'collected' ? Database : Globe"
                  >
                    {{ collectionStatus(site.collection_state).text }}
                  </StatusBadge>
                  <StatusBadge
                    :tone="authorizationStatus(site.authorization_state).tone"
                    :icon="
                      site.authorization_state === 'authorized'
                        ? ShieldCheck
                        : site.authorization_state === 'expired'
                          ? TriangleAlert
                          : ShieldOff
                    "
                  >
                    {{ authorizationStatus(site.authorization_state).text }}
                  </StatusBadge>
                </div>
              </div>
            </div>

            <div class="flex flex-wrap gap-2">
              <Button variant="outline" size="sm" @click="emit('open', site.id)">打开分组</Button>
              <Button
                v-if="tab === 'uncollected'"
                size="sm"
                :disabled="busy || collectingId === site.id"
                @click="emit('collect', site.id)"
              >
                <LoaderCircle
                  v-if="collectingId === site.id"
                  class="size-4 animate-spin motion-reduce:animate-none"
                  aria-hidden="true"
                />
                <Plus v-else aria-hidden="true" />
                {{ collectingId === site.id ? '收录中' : '收录' }}
              </Button>
            </div>
          </div>
        </li>
      </ul>
      <p class="text-xs text-muted-foreground">
        {{
          tab === 'uncollected'
            ? '收录只保存基础资料与公开快照，不授权、不上架、不提交试测。'
            : '已收录与已授权分开计算；线路是否已上架在站点详情里按分组统计。'
        }}
      </p>
    </template>
  </div>
</template>
