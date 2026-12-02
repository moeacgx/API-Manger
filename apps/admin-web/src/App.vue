<script setup lang="ts">
import { ref } from 'vue'
import ChannelCatalog from '@/components/catalog/ChannelCatalog.vue'
import IntakePage from '@/components/intake/IntakePage.vue'
import AppShell from '@/components/shell/AppShell.vue'
import ReadinessPanel from '@/components/shell/ReadinessPanel.vue'
import { useReadiness } from '@/composables/useReadiness'
import type { AppPage } from '@/lib/app-pages'

const page = ref<AppPage>('readiness')
const { state, check } = useReadiness()
</script>

<template>
  <AppShell :page="page" @navigate="page = $event">
    <!-- 保留目录页的筛选条件和内存中的令牌，切换页面后返回仍停在原来的视图。 -->
    <KeepAlive>
      <ReadinessPanel v-if="page === 'readiness'" :view="state" @retry="check" />
      <ChannelCatalog v-else-if="page === 'catalog'" />
      <IntakePage v-else />
    </KeepAlive>
  </AppShell>
</template>
