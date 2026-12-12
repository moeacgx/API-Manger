<script setup lang="ts">
import { computed, onActivated, onDeactivated, watch } from 'vue'
import { BookOpen } from '@lucide/vue'
import type { ConsultationApi } from '@/api/consultation'
import type { KnowledgeApi } from '@/api/knowledge'
import { useConsultation } from '@/composables/useConsultation'
import { useKnowledgeHistory } from '@/composables/useKnowledgeHistory'
import AssistantKnowledge from './AssistantKnowledge.vue'
import AssistantTargetPicker from './AssistantTargetPicker.vue'

// 知识库是独立视图：先用获准目标选择器选一个目标，再显式打开条目；点击条目才读取版本历史。
// 切换目标、离开页签、退出或 401/403 都清除条目与历史；不预取、不写入、不审批。

const props = withDefaults(
  defineProps<{ api?: ConsultationApi; knowledgeApi?: KnowledgeApi; autoLoad?: boolean }>(),
  { autoLoad: true },
)

const consultation = useConsultation({ api: props.api, autoLoad: props.autoLoad })
const knowledge = useKnowledgeHistory({ api: props.knowledgeApi })
const { targets, chat } = consultation
const { entries, history } = knowledge

const selector = computed(() => chat.value.target?.selector ?? null)

watch(
  () => chat.value.target,
  () => knowledge.reset(),
)

function openKnowledge() {
  const target = chat.value.target
  if (target !== null) void knowledge.open(target.selector)
}

let deactivatedOnce = false
onDeactivated(() => {
  deactivatedOnce = true
  consultation.reset()
  knowledge.reset()
})
onActivated(() => {
  if (!deactivatedOnce) return
  deactivatedOnce = false
  void consultation.refresh()
})
</script>

<template>
  <section class="grid gap-6 lg:grid-cols-[18rem_minmax(0,1fr)] lg:items-start" aria-labelledby="agent-knowledge-heading" data-testid="assistant-knowledge-view">
    <div class="min-w-0 space-y-2">
      <h2 id="agent-knowledge-heading" class="flex items-center gap-2 text-sm font-semibold">
        <BookOpen class="size-4" aria-hidden="true" />
        知识库
      </h2>
      <p class="text-[11px] leading-5 text-muted-foreground">
        选择一个获准目标后再显式打开条目；不会预取，也不会把条目当作操作参数。
      </p>
      <AssistantTargetPicker
        :state="targets"
        :selected="chat.target"
        @select="consultation.select($event)"
        @load-more="consultation.loadMore()"
        @refresh="consultation.refresh()"
      />
      <p class="text-[11px] text-muted-foreground">
        已读取 {{ targets.items.length }} 个获准目标{{ targets.next !== null ? ' · 仍有续查位置' : '' }}
      </p>
    </div>

    <div class="min-w-0">
      <p v-if="chat.target === null" class="rounded-md border border-dashed p-4 text-sm text-muted-foreground" data-testid="assistant-knowledge-view-prompt">
        请先在左侧选择一个目标。只有被选中的目标才可打开知识区；没有权限的目标不会出现。
      </p>
      <AssistantKnowledge
        v-else
        :selector="selector"
        :entries="entries"
        :history="history"
        @open="openKnowledge"
        @refresh="knowledge.refreshEntries()"
        @load-more="knowledge.loadMoreEntries()"
        @select="knowledge.selectEntry($event)"
        @more-history="knowledge.loadMoreHistory()"
        @retry-history="knowledge.retryHistory()"
      />
    </div>
  </section>
</template>
