<script setup lang="ts">
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'

// 撤销、停用等不可忽视的操作统一用这个确认对话框，不使用浏览器原生弹窗。
// 关闭、Esc 与点击遮罩都只是取消；确认后由调用方发出一次请求。
defineProps<{
  open: boolean
  title: string
  description: string
  confirmLabel: string
  busy?: boolean
}>()
const emit = defineEmits<{ 'update:open': [open: boolean]; confirm: [] }>()
</script>

<template>
  <Dialog :open="open" @update:open="emit('update:open', $event)">
    <DialogContent class="p-5">
      <DialogTitle>{{ title }}</DialogTitle>
      <DialogDescription class="mt-2">{{ description }}</DialogDescription>
      <div class="mt-5 flex flex-wrap justify-end gap-2">
        <Button variant="outline" @click="emit('update:open', false)">取消</Button>
        <Button :disabled="busy" @click="emit('confirm')">{{ confirmLabel }}</Button>
      </div>
    </DialogContent>
  </Dialog>
</template>
