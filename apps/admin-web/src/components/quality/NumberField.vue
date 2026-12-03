<script setup lang="ts">
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'

// 数字字段：保持字符串输入，不把空值或非法值悄悄变成 0。
defineProps<{
  id: string
  label: string
  hint?: string
  error?: string | null
  disabled?: boolean
}>()

const model = defineModel<string>({ default: '' })
</script>

<template>
  <div class="grid gap-1">
    <Label :for="id">{{ label }}</Label>
    <Input
      :id="id"
      v-model="model"
      inputmode="numeric"
      autocomplete="off"
      :disabled="disabled"
      :aria-invalid="error ? 'true' : undefined"
      :aria-describedby="error ? `${id}-error` : hint ? `${id}-hint` : undefined"
    />
    <p v-if="hint" :id="`${id}-hint`" class="text-xs text-muted-foreground">{{ hint }}</p>
    <p v-if="error" :id="`${id}-error`" class="text-xs text-danger">{{ error }}</p>
  </div>
</template>
