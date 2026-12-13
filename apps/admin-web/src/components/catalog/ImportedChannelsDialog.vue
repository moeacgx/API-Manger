<script setup lang="ts">
import { onDeactivated, onUnmounted, ref } from 'vue'
import { catalogRequest } from '@/api/catalog'
import { Button } from '@/components/ui/button'
import { Dialog, DialogClose, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'

interface Channel {
  source: string
  id: string
  parent: string | null
  name: string
  platform: string
  entry: string | null
  site_id: string | null
  enabled: boolean
  token_count: number
  balance_scale: string | null
  groups: { id: string; name: string; available: boolean; rate: string | null }[]
}

const emit = defineEmits<{ 'open-site': [id: string] }>()
const open = ref(false)
const page = ref(1)
const loading = ref(false)
const failed = ref(false)
const data = ref<{ items: Channel[]; total: number }>()
let active: AbortController | undefined

async function load(next: number) {
  active?.abort()
  const controller = new AbortController()
  active = controller
  page.value = next
  data.value = undefined
  loading.value = true
  failed.value = false
  try {
    const result = await catalogRequest<{ items: Channel[]; total: number }>(
      `/imported-channels?page=${next}`, { signal: controller.signal },
    )
    if (controller === active) data.value = result
  } catch {
    if (controller === active) failed.value = true
  } finally {
    if (controller === active) loading.value = false
  }
}

function close() {
  active?.abort()
  active = undefined
  data.value = undefined
  open.value = false
}
onDeactivated(close)
onUnmounted(close)
function showSite(id: string) {
  close()
  emit('open-site', id)
}
</script>

<template>
  <Button variant="outline" @click="open = true; load(1)">来源渠道</Button>
  <Dialog :open="open" @update:open="value => { if (!value) close() }">
    <DialogContent class="w-[min(96vw,44rem)]">
      <div class="grid min-w-0 gap-3 p-5 text-sm">
        <header class="flex items-start justify-between gap-3">
          <div>
            <DialogTitle>来源渠道</DialogTitle>
            <DialogDescription>ApiPanelWatch 导入时的状态和倍率。接入、上架和报价需单独核对。</DialogDescription>
          </div>
          <DialogClose as-child><Button variant="ghost" size="sm">关闭</Button></DialogClose>
        </header>
        <p v-if="loading" role="status">正在读取渠道…</p>
        <div v-else-if="failed" role="alert">
          无法读取来源渠道，请核对个人使用权限。
          <Button variant="outline" @click="load(page)">重试</Button>
        </div>
        <template v-else-if="data">
          <p v-if="!data.total">尚未导入来源渠道。</p>
          <div v-else class="max-h-[55dvh] min-w-0 divide-y overflow-y-auto break-all">
            <article v-for="c in data.items" :key="`${c.source}/${c.id}`" class="space-y-1 py-3">
              <div class="flex flex-wrap items-center justify-between gap-2">
                <strong>{{ c.name }} #{{ c.id }}</strong>
                <span :class="c.enabled ? 'text-muted-foreground' : 'text-destructive'">{{ c.enabled ? '来源已启用' : '来源已停用' }}</span>
              </div>
              <p class="text-muted-foreground">{{ c.source }} · {{ c.platform }}<span v-if="c.parent"> · 父渠道 #{{ c.parent }}</span> · 令牌记录 {{ c.token_count }} 条 · 余额比例 {{ c.balance_scale ?? '未知' }}</p>
              <div class="flex flex-wrap items-center gap-2">
                <span>{{ c.entry ?? '站点地址待核对' }}</span>
                <Button v-if="c.site_id" size="sm" variant="outline" @click="showSite(c.site_id)">查看站点</Button>
              </div>
              <details v-if="c.groups.length">
                <summary class="cursor-pointer py-2">{{ c.groups.length }} 个来源分组</summary>
                <ul class="space-y-1">
                  <li v-for="g in c.groups" :key="g.id" class="flex flex-wrap justify-between gap-1">
                    <span>{{ g.name }} #{{ g.id }}</span>
                    <span class="tabular-nums">{{ g.available ? '可用' : '不可用' }} · {{ g.rate === null ? '倍率未知' : `${g.rate}×` }}</span>
                  </li>
                </ul>
              </details>
              <p v-else>无来源分组</p>
            </article>
          </div>
          <footer v-if="data.total" class="flex flex-wrap items-center justify-between gap-2">
            <span role="status">共 {{ data.total }} 条渠道 · 第 {{ page }} 页</span>
            <div class="flex gap-2">
              <Button variant="outline" :disabled="page === 1" @click="load(page - 1)">上一页</Button>
              <Button variant="outline" :disabled="page * 10 >= data.total" @click="load(page + 1)">下一页</Button>
            </div>
          </footer>
        </template>
      </div>
    </DialogContent>
  </Dialog>
</template>
