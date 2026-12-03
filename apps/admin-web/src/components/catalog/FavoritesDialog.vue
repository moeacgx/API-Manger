<script setup lang="ts">
import { Button } from '@/components/ui/button'
import { Dialog, DialogClose, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import type { useFavorites } from '@/composables/useFavorites'
import FavoritesPanel from './FavoritesPanel.vue'

// 个人收藏入口：收藏不属于“模型 / 已收录 / 未收录”任何一页，也不改变收录状态，
// 所以放在对话框里，打开分组后交给站点抽屉。
defineProps<{ open: boolean; favorites: ReturnType<typeof useFavorites> }>()
const emit = defineEmits<{ 'update:open': [open: boolean]; 'open-site': [id: string] }>()
</script>

<template>
  <Dialog :open="open" @update:open="(value) => emit('update:open', value)">
    <DialogContent class="w-[min(96vw,40rem)]">
      <div class="grid gap-4 p-5">
        <header class="flex items-start justify-between gap-3">
          <div>
            <DialogTitle>我的收藏</DialogTitle>
            <DialogDescription>只保存你自己的站点收藏，随时可以取消。</DialogDescription>
          </div>
          <DialogClose as-child>
            <Button variant="ghost" size="sm">关闭</Button>
          </DialogClose>
        </header>
        <FavoritesPanel :favorites="favorites" @open="(id) => emit('open-site', id)" />
      </div>
    </DialogContent>
  </Dialog>
</template>
