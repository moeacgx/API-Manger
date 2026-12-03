<script setup lang="ts">
import { computed, type Component } from 'vue'
import {
  CalendarClock,
  CircleSlash,
  CircleCheck,
  Clock3,
  FileWarning,
  Inbox,
  ListX,
} from '@lucide/vue'
import { Badge } from '@/components/ui/badge'
import type { TrafficState } from '@/api/traffic'
import { formatState } from './format'

// 状态同时给图标和文字：去掉颜色也能读懂，也不从中暗示健康或结论。
const props = withDefaults(
  defineProps<{
    state: TrafficState
    /** 第一页摘要与续页的末页标记用不同的语气：末页不是证据状态。 */
    role?: 'observation' | 'page'
  }>(),
  { role: 'observation' },
)

const TONES: Record<TrafficState, 'neutral' | 'success' | 'warning' | 'danger'> = {
  NeverObserved: 'neutral',
  EndOfPage: 'neutral',
  Observed: 'success',
  Stale: 'warning',
  Expired: 'warning',
  NoSamples: 'warning',
  NoMatchingRow: 'warning',
}

const ICONS: Record<TrafficState, Component> = {
  NeverObserved: Inbox,
  EndOfPage: ListX,
  Observed: CircleCheck,
  Stale: Clock3,
  Expired: CalendarClock,
  NoSamples: CircleSlash,
  NoMatchingRow: FileWarning,
}

const label = computed(() => {
  if (props.state === 'EndOfPage' && props.role === 'page') return '已到末页（没有更早记录）'
  return formatState(props.state)
})
</script>

<template>
  <Badge :variant="TONES[state]" :data-traffic-state="state">
    <component :is="ICONS[state]" aria-hidden="true" />
    {{ label }}
  </Badge>
</template>
