<script setup lang="ts">
import { computed, onActivated, onDeactivated, onMounted, ref, type Component } from 'vue'
import { BookOpen, ClipboardCheck, History, Settings, X } from '@lucide/vue'
import type { ConsultationApi } from '@/api/consultation'
import { modelConnectionApi, type ModelConnectionApi } from '@/api/agent-model-connection'
import type { KnowledgeApi } from '@/api/knowledge'
import type { OpsAgentApi } from '@/api/ops-agent'
import { Button } from '@/components/ui/button'
import { Dialog, DialogClose, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import AssistantActionPanel from './AssistantActionPanel.vue'
import AssistantKnowledgeView from './AssistantKnowledgeView.vue'
import AssistantRunsView from './AssistantRunsView.vue'
import AssistantSettingsView from './AssistantSettingsView.vue'
import OperationsAssistantPage from './OperationsAssistantPage.vue'

// 运营助手工作台：内容区就是聊天；运行历史、知识库、Agent 设置与操作预览收进右上角的小图标，
// 点开才在右侧抽屉里挂载并读取，关闭即卸载。聊天一直留在抽屉后面，问答与草稿不受影响。
// 操作预览只使用服务端返回的已有待确认任务：显式生成 → 提交 → 管理员批准/驳回；聊天与打开工具都不写入。

const props = withDefaults(
  defineProps<{
    role?: string
    agentApi?: OpsAgentApi
    consultationApi?: ConsultationApi
    knowledgeApi?: KnowledgeApi
    modelConnectionApi?: ModelConnectionApi
  }>(),
  { role: 'reader' },
)

type ToolId = 'runs' | 'knowledge' | 'settings' | 'actions'
interface Tool {
  id: ToolId
  label: string
  description: string
  icon: Component
  /** 抽屉宽度：知识库要放目标选择与条目两栏，其余窄一些。 */
  width: string
}

const TOOLS: Tool[] = [
  { id: 'runs', label: '运行历史', description: '只列近期记录，展开查看同一次运行的阶段与审批。', icon: History, width: 'max-w-2xl' },
  { id: 'knowledge', label: '知识库', description: '按获准目标只读查看知识条目与版本历史。', icon: BookOpen, width: 'max-w-4xl' },
  { id: 'settings', label: 'Agent 设置', description: '模型连接与默认模型，操作审批单独管理。', icon: Settings, width: 'max-w-2xl' },
  { id: 'actions', label: '操作预览', description: '仅限已有待确认任务；批准前不会进入执行。', icon: ClipboardCheck, width: 'max-w-xl' },
]

// 关闭时保留 tool，让抽屉滑出动画期间内容不闪空；内容只在抽屉打开（Reka 挂载内容）时存在。
const open = ref(false)
// 服务端保存回执确认过的默认模型：只在本次会话内存里，供聊天输入框控制行显示；离开页面即清除。
const defaultModel = ref<string | null>(null)
const generation = ref(0)
async function loadDefault() {
  const seq = ++generation.value
  try {
    const saved = await (props.modelConnectionApi ?? modelConnectionApi).fetchModelConnection()
    if (seq === generation.value) defaultModel.value = saved.defaultModel
  } catch { if (seq === generation.value) defaultModel.value = null }
}
onMounted(loadDefault)
let inactive = false
onActivated(() => { if (inactive) void loadDefault(); inactive = false })
const tool = ref<ToolId>('runs')
const current = computed(() => TOOLS.find((item) => item.id === tool.value)!)

function openTool(id: ToolId) {
  tool.value = id
  open.value = true
}

function dismissUnavailable() {
  tool.value = 'runs'
  open.value = false
}

// 离开页面（KeepAlive 停用）时收起抽屉；各工具内部自己取消在途请求。
onDeactivated(() => {
  inactive = true
  generation.value++
  open.value = false
  defaultModel.value = null
})
</script>

<template>
  <div class="relative" data-testid="agent-workspace">
    <h1 class="mb-3 text-2xl font-semibold">运营助手</h1>

    <div
      class="mb-4 flex flex-wrap items-center gap-1 border-b pb-2"
      role="toolbar"
      aria-label="运营助手工具"
      data-testid="agent-toolbar"
    >
      <span class="mr-2 rounded-lg bg-primary/10 px-3 py-2 text-sm font-medium text-primary">Agent 对话</span>
      <Button
        v-for="item in TOOLS"
        :key="item.id"
        type="button"
        variant="ghost"
        size="sm"
        class="px-2 text-muted-foreground pointer-coarse:min-h-11"
        :aria-label="item.label"
        :title="item.label"
        aria-haspopup="dialog"
        :data-testid="`agent-tool-${item.id}`"
        @click="openTool(item.id)"
      >
        <component :is="item.icon" aria-hidden="true" />{{ item.label }}
      </Button>
    </div>

    <OperationsAssistantPage :api="props.consultationApi" :default-model="defaultModel" />

    <Dialog :open="open" @update:open="open = $event">
      <DialogContent side="right" :class="current.width" data-testid="agent-tool-drawer">
        <header class="flex items-center justify-between gap-3 border-b px-4 py-2">
          <div class="min-w-0">
            <DialogTitle class="truncate text-base">{{ current.label }}</DialogTitle>
            <DialogDescription class="truncate text-xs">{{ current.description }}</DialogDescription>
          </div>
          <DialogClose as-child>
            <Button type="button" variant="ghost" size="sm" class="w-9 px-0 pointer-coarse:min-h-11 pointer-coarse:w-11" aria-label="关闭" title="关闭">
              <X aria-hidden="true" />
            </Button>
          </DialogClose>
        </header>

        <div class="min-h-0 flex-1 overflow-y-auto p-4" :data-testid="`agent-tool-${current.id}-panel`">
          <AssistantRunsView v-if="current.id === 'runs'" :api="props.agentApi" />
          <AssistantKnowledgeView
            v-else-if="current.id === 'knowledge'"
            :api="props.consultationApi"
            :knowledge-api="props.knowledgeApi"
          />
          <AssistantSettingsView
            v-else-if="current.id === 'settings'"
            :role="props.role"
            :api="props.agentApi"
            :model-connection-api="props.modelConnectionApi"
            @default-model="generation++; defaultModel = $event"
            @dismiss-unavailable="dismissUnavailable"
          />
          <AssistantActionPanel v-else :role="props.role" :api="props.agentApi" />
        </div>
      </DialogContent>
    </Dialog>
  </div>
</template>
