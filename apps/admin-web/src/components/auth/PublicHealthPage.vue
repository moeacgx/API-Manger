<script setup lang="ts">
import { ArrowLeft } from '@lucide/vue'
import { Button } from '@/components/ui/button'
import ReadinessPanel from '@/components/shell/ReadinessPanel.vue'
import type { ReadinessView } from '@/composables/useReadiness'
import AuthLayout from './AuthLayout.vue'

// 健康页是登录前唯一可见的内容：只显示后端就绪状态，不含任何管理数据。
defineProps<{ view: ReadinessView }>()
const emit = defineEmits<{ retry: []; back: [] }>()
</script>

<template>
  <AuthLayout>
    <h1 class="mb-6 text-3xl font-semibold tracking-tight">服务运行状态</h1>
    <ReadinessPanel :view="view" @retry="emit('retry')" />
    <div class="mt-6 border-t pt-4">
      <Button variant="ghost" size="sm" @click="emit('back')">
        <ArrowLeft aria-hidden="true" />
        返回登录
      </Button>
    </div>
  </AuthLayout>
</template>
