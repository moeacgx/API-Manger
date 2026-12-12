<script setup lang='ts'>
import { computed } from 'vue'
import { Database, Globe, LoaderCircle, TriangleAlert } from '@lucide/vue'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import type { useFavorites } from '@/composables/useFavorites'
import { describeCatalogError, isRetryable } from '@/lib/catalog-error'
import { collectionStatus, formatTimestamp } from '@/lib/catalog-format'
import FavoriteButton from './FavoriteButton.vue'
import SiteIcon from './SiteIcon.vue'
import StatusBadge from './StatusBadge.vue'

// 个人收藏列表：服务端按站点 ID 游标分页，只返回当前会话用户的收藏。
// 取消收藏后条目保留到下次重新读取，避免误点后找不到入口；收藏不改变收录、授权、分类、上架、试测或同步。
const props = defineProps<{ favorites: ReturnType<typeof useFavorites> }>()
const emit = defineEmits<{ open: [id: string] }>()

const list = computed(() => props.favorites.list.value)
const failure = computed(() => (list.value.phase === 'error' ? describeCatalogError(list.value.error) : null))

function hostOf(url: string): string {
  try {
    return new URL(url).hostname
  } catch {
    return url
  }
}
</script>

<template>
  <section aria-labelledby='favorites-title' class='space-y-3'>
    <div>
      <h3 id='favorites-title' class='text-sm font-semibold text-foreground'>我的收藏</h3>
      <p class='mt-0.5 text-xs text-muted-foreground'>
        收藏只属于当前登录的账号，由服务端会话决定所有者；收藏不改变站点的收录、授权、分类、上架、试测或同步。
      </p>
    </div>

    <p v-if='list.phase === "loading" && list.items.length === 0' role='status' class='flex items-center gap-2 text-sm text-muted-foreground'>
      <LoaderCircle class='size-4 animate-spin motion-reduce:animate-none' aria-hidden='true' />
      正在读取收藏…
    </p>

    <Alert v-else-if='failure' variant='destructive'>
      <TriangleAlert class='mt-0.5 size-5 shrink-0 text-danger' aria-hidden='true' />
      <div class='grid gap-1'>
        <AlertTitle>{{ failure.title }}</AlertTitle>
        <AlertDescription>{{ failure.detail }}</AlertDescription>
        <div v-if='isRetryable(list.error)'>
          <Button variant='outline' size='sm' class='mt-2' data-action='retry-favorites' @click='favorites.loadFirst()'>重试</Button>
        </div>
      </div>
    </Alert>

    <p v-else-if='list.phase === "ready" && list.items.length === 0' class='text-sm text-muted-foreground'>
      还没有收藏。在站点列表或站点详情里点“收藏”，它就会出现在这里。
    </p>

    <ul v-if='list.items.length' class='divide-y border-y'>
      <li v-for='item in list.items' :key='item.site_id' class='flex flex-wrap items-center justify-between gap-3 py-3'>
        <div class='flex min-w-0 items-center gap-3'>
          <SiteIcon :site-id='item.site_id' :name='item.name' />
          <div class='min-w-0'>
            <p class='text-sm font-medium break-words text-foreground'>{{ item.name }}</p>
            <p class='text-xs break-all text-muted-foreground'>{{ hostOf(item.entry_url) }} · 收藏于 {{ formatTimestamp(item.created_at) }}</p>
            <StatusBadge class='mt-1' :tone='collectionStatus(item.collected ? "collected" : "uncollected").tone' :icon='item.collected ? Database : Globe'>
              {{ collectionStatus(item.collected ? 'collected' : 'uncollected').text }}
            </StatusBadge>
          </div>
        </div>
        <div class='flex flex-wrap items-center gap-2'>
          <FavoriteButton
            :site-name='item.name'
            :status='favorites.status(item.site_id)'
            :pending='favorites.pending.value.has(item.site_id)'
            @add='favorites.add(item.site_id)'
            @remove='favorites.remove(item.site_id)'
          />
          <Button variant='outline' size='sm' data-action='open-site' @click='emit("open", item.site_id)'>打开分组</Button>
        </div>
      </li>
    </ul>

    <div v-if='list.nextAfter !== null'>
      <Button variant='outline' size='sm' data-action='more-favorites' :disabled='list.phase === "loading"' @click='favorites.loadMore()'>加载更多收藏</Button>
    </div>
  </section>
</template>
