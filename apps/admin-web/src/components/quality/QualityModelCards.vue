<script setup lang="ts">
import type { CheckKind } from '@/api/quality'
import type { CardMetricKey, ModelCard } from '@/lib/quality-card'
import QualityModelCard from './QualityModelCard.vue'

// 默认结果视图的模型卡片列表：一张卡只代表一个精确渠道/分组/模型/来源/映射版本。
// 列由所有卡片里出现过的已勾选测项决定，保证卡片之间可比；没有证据的格子显示“—”。

defineProps<{
  cards: ModelCard[]
  checks: CheckKind[]
  metrics: CardMetricKey[]
  canEditChannel?: boolean
}>()

const emit = defineEmits<{
  'open-channel': [{ siteId: string; intent: 'groups' | 'edit' }]
}>()
</script>

<template>
  <div
    v-if="cards.length > 0"
    class="grid gap-3 xl:grid-cols-2"
    data-testid="model-card-list"
  >
    <QualityModelCard
      v-for="card in cards"
      :key="card.key"
      :card="card"
      :checks="checks"
      :metrics="metrics"
      :can-edit-channel="canEditChannel"
      @open-channel="emit('open-channel', $event)"
    />
  </div>

  <p
    v-else
    class="rounded-lg border border-dashed bg-card px-3 py-4 text-center text-sm text-muted-foreground"
    data-testid="model-cards-empty"
  >
    当前勾选的测项在这些已加载证据里没有可展示的结果；换一组测项，或从「每次运行」查看逐轮证据。
  </p>
</template>
