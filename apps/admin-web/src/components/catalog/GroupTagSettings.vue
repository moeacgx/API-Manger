<script setup lang="ts">
import { onActivated, onDeactivated, ref, watch } from 'vue'
import { Button } from '@/components/ui/button'
import { useTaxonomy } from '@/composables/useTaxonomy'
import TaxonomyManagerDialog from './TaxonomyManagerDialog.vue'

const taxonomy = useTaxonomy({ autoLoad: false })
const open = ref(false)
function refresh() {
  void taxonomy.loadOverview()
}
watch(open, visible => {
  if (visible) {
    refresh()
    void taxonomy.loadHistory()
  }
})
onActivated(() => { if (taxonomy.overview.value.phase !== 'loading') refresh() })
onDeactivated(() => { open.value = false })
refresh()
</script>

<template>
  <section class="rounded-xl border bg-card p-4">
    <div class="flex flex-wrap items-center justify-between gap-3">
      <div>
        <h2 class="text-base font-semibold">分组标签</h2>
        <p v-if="taxonomy.overview.value.phase === 'ready'" class="mt-1 text-sm text-muted-foreground">
          {{ taxonomy.rules.value.filter(r => r.kind === 'tag' && r.configuration.active).length }} 个启用标签 · Agent 兜底{{ taxonomy.overview.value.data?.tag_agent_enabled ? '已开启' : '已关闭' }}
        </p>
        <p v-else-if="taxonomy.overview.value.phase === 'error'" role="alert">读取规则失败</p>
      </div>
      <Button @click="open = true">配置分组标签</Button>
    </div>
    <TaxonomyManagerDialog v-model:open="open" :taxonomy="taxonomy" />
  </section>
</template>
