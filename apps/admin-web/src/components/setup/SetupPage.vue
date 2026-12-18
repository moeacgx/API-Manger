<script setup lang="ts">
import { computed, onActivated, onBeforeUnmount, onDeactivated, onMounted, ref, watch } from 'vue'
import { Box, ShieldCheck, SlidersHorizontal, Tags } from '@lucide/vue'
import type { AccessApi } from '@/api/access'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import AssistantModelConnection from '../ops-assistant/AssistantModelConnection.vue'
import AccessSettingsSection from './AccessSettingsSection.vue'
import GroupTagSettings from '../catalog/GroupTagSettings.vue'
import PlanDefaultsSection from './PlanDefaultsSection.vue'

const props = defineProps<{ api?: AccessApi; ownerId?: number; role?: string }>()
const admin = computed(() => props.role === 'administrator')
const sections = [
  { value: 'defaults', label: '试测默认值', icon: SlidersHorizontal, adminOnly: true },
  { value: 'tags', label: '分组标签', icon: Tags, adminOnly: true },
  { value: 'model', label: '模型连接', icon: Box, adminOnly: true },
  { value: 'security', label: '账号安全', icon: ShieldCheck, adminOnly: false },
] as const
const available = computed(() => sections.filter(item => !item.adminOnly || admin.value))
const tab = ref<string>('defaults')
const securityVisited = ref(false)
const expanded = ref(false)
const active = ref(true)
watch([() => props.ownerId, admin], () => {
  tab.value = admin.value ? 'defaults' : 'security'
  securityVisited.value = !admin.value
  expanded.value = false
}, { immediate: true })

function select(value: string | number) {
  if (typeof value !== 'string' || !available.value.some(item => item.value === value)) return
  tab.value = value
  if (value === 'security') securityVisited.value = true
  if (value !== 'model') expanded.value = false
}

// Use the available panel width, not the viewport: the app sidebar also takes space.
const container = ref<HTMLElement | null>(null)
const vertical = ref(false)
let observer: ResizeObserver | undefined
onMounted(() => {
  if (!container.value) return
  vertical.value = container.value.clientWidth > 760
  if (typeof ResizeObserver === 'undefined') return
  observer = new ResizeObserver(([entry]) => {
    if (entry && entry.contentRect.width > 0) vertical.value = entry.contentRect.width > 760
  })
  observer.observe(container.value)
})
onBeforeUnmount(() => observer?.disconnect())
onDeactivated(() => {
  active.value = false
  expanded.value = false
})
onActivated(() => { active.value = true })
</script>

<template>
  <div v-if="ownerId" ref="container" class="min-w-0 max-w-full">
    <Tabs
      :key="ownerId"
      :model-value="tab"
      :orientation="vertical ? 'vertical' : 'horizontal'"
      class="grid min-w-0 items-start gap-4"
      :class="vertical ? 'grid-cols-[12.75rem_minmax(0,1fr)] gap-7' : 'grid-cols-1'"
      @update:model-value="select"
    >
      <TabsList
        aria-label="设置分类"
        class="flex min-w-0 flex-nowrap bg-transparent p-1.5"
        :class="vertical ? 'flex-col items-stretch' : 'overflow-x-auto overscroll-x-contain'"
      >
        <TabsTrigger
          v-for="item in available" :key="item.value" :value="item.value"
          class="min-h-11 shrink-0 justify-start whitespace-nowrap rounded-lg hover:bg-muted data-[state=active]:bg-primary/10 data-[state=active]:text-primary data-[state=active]:shadow-none"
          :class="vertical ? 'border-l-2 border-transparent data-[state=active]:border-primary' : 'border-b-2 border-transparent data-[state=active]:border-primary'"
        >
          <component :is="item.icon" class="size-4" aria-hidden="true" />
          {{ item.label }}
        </TabsTrigger>
      </TabsList>

      <!-- Keep the actual editor mounted, including validation and revision conflicts. -->
      <TabsContent v-if="admin" value="defaults" force-mount class="min-w-0 data-[state=inactive]:hidden">
        <PlanDefaultsSection />
      </TabsContent>
      <TabsContent v-if="admin" value="tags" class="min-w-0">
        <GroupTagSettings />
      </TabsContent>
      <TabsContent v-if="admin" value="model" class="min-w-0 space-y-4 [overflow-wrap:anywhere]">
        <details
          class="rounded-lg border bg-card p-4 text-sm"
          :open="expanded"
          @toggle="expanded = ($event.currentTarget as HTMLDetailsElement).open"
        >
          <summary class="cursor-pointer rounded-sm font-semibold focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring">
            运营助手模型 <span class="ml-2 font-normal text-primary">{{ expanded ? '收起' : '连接设置' }}</span>
          </summary>
          <p class="mt-3 text-sm text-muted-foreground">用于运营对话与标签建议。</p>
          <AssistantModelConnection
            v-if="active && expanded && tab === 'model'" class="mt-4" :role="role"
            @dismiss-unavailable="expanded = false"
          />
        </details>
      </TabsContent>
      <TabsContent value="security" force-mount class="min-w-0 data-[state=inactive]:hidden">
        <AccessSettingsSection
          v-if="securityVisited" :api="api" :owner-id="ownerId" :active="active && tab === 'security'"
        />
      </TabsContent>
    </Tabs>
  </div>

  <section v-else class="space-y-5" aria-labelledby="setup-title">
    <section v-if="admin" class="space-y-4" aria-label="全局参数">
      <h2 class="text-lg font-semibold">全局参数</h2>
      <PlanDefaultsSection />
      <GroupTagSettings />
      <AssistantModelConnection :role="role" />
      <p class="text-sm text-muted-foreground">站点账号请在渠道管理中设置。</p>
    </section>
    <AccessSettingsSection :api="api" />
  </section>
</template>
