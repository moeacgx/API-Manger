<script setup lang="ts">
import { ref } from 'vue'
import { BookOpen, History, MessageSquare, Settings } from '@lucide/vue'
import type { ConsultationApi } from '@/api/consultation'
import type { KnowledgeApi } from '@/api/knowledge'
import type { OpsAgentApi } from '@/api/ops-agent'
import { HelpTip } from '@/components/ui/help'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import AssistantActionPanel from './AssistantActionPanel.vue'
import AssistantKnowledgeView from './AssistantKnowledgeView.vue'
import AssistantRunsView from './AssistantRunsView.vue'
import AssistantSettingsView from './AssistantSettingsView.vue'
import OperationsAssistantPage from './OperationsAssistantPage.vue'

// 运营助手工作台：顶栏独立入口；默认对话，内部切换对话、运行历史、知识库与 Agent 设置。
// 页签内容未打开不挂载，因此不会预取历史、知识或设置；切走即卸载，在途请求由各自的组合式函数取消。
// 对话沿用既有授权选择、提问与可展开证据；操作预览只接受服务端返回的已有待确认任务。

const props = withDefaults(
  defineProps<{
    role?: string
    agentApi?: OpsAgentApi
    consultationApi?: ConsultationApi
    knowledgeApi?: KnowledgeApi
  }>(),
  { role: 'reader' },
)

const tab = ref<'chat' | 'runs' | 'knowledge' | 'settings'>('chat')
function onTab(value: string | number) {
  if (value === 'chat' || value === 'runs' || value === 'knowledge' || value === 'settings') {
    tab.value = value
  }
}
</script>

<template>
  <div class="space-y-4" data-testid="agent-workspace">
    <Tabs :model-value="tab" orientation="vertical" class="grid gap-4 md:grid-cols-[10.5rem_minmax(0,1fr)] md:items-start" @update:model-value="onTab">
      <TabsList
        aria-label="运营助手工作区"
        class="flex w-full flex-wrap gap-1 rounded-lg border bg-card p-1.5 md:flex-col md:items-stretch"
      >
        <TabsTrigger value="chat" data-testid="agent-tab-chat" class="justify-start">
          <MessageSquare aria-hidden="true" />
          对话
        </TabsTrigger>
        <TabsTrigger value="runs" data-testid="agent-tab-runs" class="justify-start">
          <History aria-hidden="true" />
          运行历史
        </TabsTrigger>
        <TabsTrigger value="knowledge" data-testid="agent-tab-knowledge" class="justify-start">
          <BookOpen aria-hidden="true" />
          知识库
        </TabsTrigger>
        <TabsTrigger value="settings" data-testid="agent-tab-settings" class="justify-start">
          <Settings aria-hidden="true" />
          Agent 设置
        </TabsTrigger>
        <HelpTip label="工作台边界">
          对话解释已核验的目录试测证据；知识库按目标只读；历史只列近期记录。
          审批仅针对已有待确认任务，管理员批准后才创建模拟绑定队列任务。
        </HelpTip>
      </TabsList>

      <div class="min-w-0">
        <TabsContent value="chat" data-testid="agent-tabpanel-chat">
          <div class="grid gap-6 xl:grid-cols-[minmax(0,1fr)_21rem] xl:items-start">
            <OperationsAssistantPage
              :api="props.consultationApi"
              :knowledge-api="props.knowledgeApi"
              :show-knowledge="false"
            />
            <AssistantActionPanel :role="props.role" :api="props.agentApi" />
          </div>
        </TabsContent>

        <TabsContent value="runs" data-testid="agent-tabpanel-runs">
          <AssistantRunsView :api="props.agentApi" />
        </TabsContent>

        <TabsContent value="knowledge" data-testid="agent-tabpanel-knowledge">
          <AssistantKnowledgeView :api="props.consultationApi" :knowledge-api="props.knowledgeApi" />
        </TabsContent>

        <TabsContent value="settings" data-testid="agent-tabpanel-settings">
          <AssistantSettingsView :role="props.role" :api="props.agentApi" />
        </TabsContent>
      </div>
    </Tabs>
  </div>
</template>
