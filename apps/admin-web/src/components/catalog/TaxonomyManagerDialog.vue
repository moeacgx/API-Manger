<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { LoaderCircle, Plus, Power, Save, SquarePen, TriangleAlert } from '@lucide/vue'
import { setTagAgent } from '@/api/taxonomy'
import type { RuleConfiguration, RuleKind, TaxonomyRule } from '@/api/taxonomy'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Dialog, DialogClose, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import type { useTaxonomy } from '@/composables/useTaxonomy'
import { describeCatalogError } from '@/lib/catalog-error'
import { formatTimestamp } from '@/lib/catalog-format'
import RuleEditorForm from './RuleEditorForm.vue'
import StatusBadge from './StatusBadge.vue'

// 分类与标签配置：规则列表、公共模板、版本历史。
// 稳定键和父分类创建后不可改；停用代替删除；配置变更不改写人工确认的分类。
const props = defineProps<{ open: boolean; taxonomy: ReturnType<typeof useTaxonomy> }>()
const emit = defineEmits<{ 'update:open': [open: boolean] }>()

type Mode = { kind: 'list' } | { kind: 'create' } | { kind: 'edit'; rule: TaxonomyRule }
const mode = ref<Mode>({ kind: 'list' })
const templateDraft = ref('')

const state = computed(() => props.taxonomy.overview.value)
const history = computed(() => props.taxonomy.history.value)
const failure = computed(() => props.taxonomy.failure.value)
const saving = computed(() => props.taxonomy.saving.value)
const switching = ref(false)
const switchError = ref('')
async function toggleAgent() {
  const current = state.value.data
  if (!current || switching.value || saving.value) return
  switchError.value = ''
  switching.value = true
  try {
    await setTagAgent(current.policy.version, !current.tag_agent_enabled)
    await Promise.all([props.taxonomy.loadOverview(), props.taxonomy.loadHistory()])
  } catch (error) {
    switchError.value = describeCatalogError(error).title
    await props.taxonomy.loadOverview()
  } finally {
    switching.value = false
  }
}
const variables = computed(() => state.value.data?.public_variables ?? [])

watch(
  () => state.value.data?.policy.template,
  (template) => {
    templateDraft.value = template ?? ''
  },
  { immediate: true },
)

watch(
  () => props.open,
  (open) => {
    if (!open) mode.value = { kind: 'list' }
  },
)

const sections = computed(() => {
  const all = props.taxonomy.rules.value
  const categories = all.filter((rule) => rule.kind === 'category')
  return categories.map((category) => ({
    category,
    tags: all.filter((rule) => rule.kind === 'tag' && rule.category_key === category.key),
  }))
})

function variableText(name: string): string {
  return '{{' + name + '}}'
}

function errorFor(scope: string): string | null {
  const current = failure.value
  return current && current.scope === scope ? describeCatalogError(current.error).detail : null
}

function editScope(): string {
  const current = mode.value
  return current.kind === 'edit' ? `rule:${current.rule.kind}:${current.rule.key}` : 'create'
}

async function submitForm(payload: {
  kind?: RuleKind
  key?: string
  categoryKey?: string | null
  configuration: RuleConfiguration
}) {
  const current = mode.value
  const result =
    current.kind === 'edit'
      ? await props.taxonomy.updateRule(current.rule, payload.configuration)
      : await props.taxonomy.createRule(payload.kind!, payload.key!, payload.categoryKey ?? null, payload.configuration)
  if (result.ok) mode.value = { kind: 'list' }
}

function saveTemplate() {
  void props.taxonomy.updateTemplate(templateDraft.value)
}

const categoryKeys = computed(() =>
  props.taxonomy.rules.value.filter((rule) => rule.kind === 'category' && rule.configuration.active).map((rule) => rule.key),
)
</script>

<template>
  <Dialog :open="open" @update:open="(value) => emit('update:open', value)">
    <DialogContent class="w-[min(96vw,48rem)]">
      <div class="grid gap-6 p-5">
        <header class="flex items-start justify-between gap-3">
          <div>
            <DialogTitle>分类与标签配置</DialogTitle>
            <DialogDescription>
              按分组名称和描述匹配，人工确认优先。
            </DialogDescription>
          </div>
          <DialogClose as-child><Button variant="ghost" size="sm">关闭</Button></DialogClose>
        </header>

        <div v-if="state.phase === 'ready' && mode.kind === 'list'" class="flex items-center justify-between gap-3 rounded-lg bg-muted/40 p-3">
          <div><h3 class="font-medium">Agent 兜底</h3><p class="text-xs text-muted-foreground">未命中或同优先级冲突时，请已配置的模型建议标签。采纳后生效。</p></div>
          <Button type="button" size="sm" :variant="state.data?.tag_agent_enabled ? 'default' : 'outline'" role="switch"
            aria-label="Agent 兜底" :aria-checked="!!state.data?.tag_agent_enabled" :disabled="saving || switching" @click="toggleAgent">
            {{ switching ? '保存中…' : state.data?.tag_agent_enabled ? '已开启' : '已关闭' }}
          </Button>
        </div>
        <p v-if="switchError" class="text-destructive" role="alert">{{ switchError }}</p>
        <p v-if="state.phase === 'loading'" role="status" class="flex items-center gap-2 text-sm text-muted-foreground">
          <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
          正在读取分类政策…
        </p>
        <Alert v-else-if="state.phase === 'error'" variant="destructive">
          <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
          <div class="grid gap-1">
            <AlertDescription>{{ describeCatalogError(state.error).detail }}</AlertDescription>
            <div><Button variant="outline" size="sm" class="mt-2" @click="taxonomy.loadOverview()">重新读取</Button></div>
          </div>
        </Alert>

        <template v-if="state.phase === 'ready'">
          <section aria-labelledby="rules-title">
            <div class="flex flex-wrap items-center justify-between gap-2">
              <h3 id="rules-title" class="text-sm font-semibold">匹配规则</h3>
              <Button v-if="mode.kind === 'list'" size="sm" data-action="new-rule" @click="mode = { kind: 'create' }">
                <Plus aria-hidden="true" />
                新增规则
              </Button>
            </div>

            <div v-if="mode.kind !== 'list'" class="mt-3 rounded-md border p-4">
              <RuleEditorForm
                :policy-version="taxonomy.policyVersion.value"
                :agent-enabled="!!state.data?.tag_agent_enabled"
                :rules="taxonomy.rules.value"
                :key="editScope()"
                :mode="mode.kind"
                :rule="mode.kind === 'edit' ? mode.rule : undefined"
                :categories="categoryKeys"
                :variables="variables"
                :saving="saving"
                :error-text="errorFor(editScope())"
                @submit="submitForm"
                @cancel="mode = { kind: 'list' }"
              />
            </div>

            <p v-if="sections.length === 0" class="mt-3 text-sm text-muted-foreground">还没有一级分类。先新增一级分类，再为它添加细标签。</p>
            <div v-for="section in mode.kind === 'list' ? sections : []" :key="section.category.key" class="mt-4">
              <ul class="divide-y border-y">
                <li v-for="rule in [section.category, ...section.tags]" :key="`${rule.kind}:${rule.key}`" class="flex flex-wrap items-center gap-3 py-2" :class="rule.kind === 'tag' ? 'pl-5' : 'font-medium'">
                  <div class="min-w-0 flex-1">
                    <p class="text-sm break-words">{{ rule.configuration.name }}</p>
                    <p class="font-mono text-xs break-all text-muted-foreground">{{ rule.key }} · v{{ rule.version }}</p>
                    <p v-if="errorFor(`rule:${rule.kind}:${rule.key}`) && mode.kind !== 'edit'" class="mt-1 text-xs text-danger">{{ errorFor(`rule:${rule.kind}:${rule.key}`) }}</p>
                  </div>
                  <StatusBadge :tone="rule.configuration.active ? 'success' : 'neutral'">{{ rule.configuration.active ? '启用' : '已停用' }}</StatusBadge>
                  <Button variant="ghost" size="sm" :aria-label="`编辑 ${rule.configuration.name}`" :title="`编辑 ${rule.configuration.name}；稳定键与父分类不可改`" :disabled="saving" @click="mode = { kind: 'edit', rule }">
                    <SquarePen aria-hidden="true" />
                  </Button>
                  <Button v-if="rule.configuration.active" variant="ghost" size="sm" :aria-label="`停用 ${rule.configuration.name}`" :title="`停用 ${rule.configuration.name}；历史确认保留，不再参与新分析`" :disabled="saving" @click="taxonomy.deactivate(rule)">
                    <Power aria-hidden="true" />
                  </Button>
                </li>
              </ul>
            </div>
          </section>

          <details><summary class="cursor-pointer text-sm font-medium">高级设置与历史</summary>
          <section aria-labelledby="template-title" class="grid gap-2">
            <h3 id="template-title" class="text-sm font-semibold">公共模板</h3>
            <p class="text-xs text-muted-foreground">下列公共变量只读：变量一次性替换，未知变量会被服务端拒绝。分组预览在站点详情里，只读且不写入任何数据。</p>
            <p class="flex flex-wrap gap-1">
              <code v-for="name in variables" :key="name" class="rounded border bg-muted px-1.5 py-0.5 text-xs">{{ variableText(name) }}</code>
            </p>
            <textarea v-model="templateDraft" aria-label="公共模板" rows="5" class="w-full rounded-md border border-input bg-card px-3 py-2 text-sm focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring" />
            <p v-if="errorFor('template')" class="text-sm text-danger">{{ errorFor('template') }}</p>
            <div class="flex justify-end">
              <Button size="sm" data-action="save-template" :disabled="saving" @click="saveTemplate">
                <Save aria-hidden="true" />
                保存公共模板
              </Button>
            </div>
          </section>

          <section aria-labelledby="history-title" class="grid gap-2">
            <h3 id="history-title" class="text-sm font-semibold">版本历史</h3>
            <p v-if="history.phase === 'ready' && history.items.length === 0" class="text-sm text-muted-foreground">还没有版本记录。</p>
            <ol v-if="history.items.length" class="divide-y border-l-2 pl-4">
              <li v-for="item in history.items" :key="item.revision" class="py-2 text-xs">
                <p class="font-medium">修订 {{ item.revision }} · {{ item.kind }} <code>{{ item.rule_key }}</code></p>
                <p class="text-muted-foreground">{{ item.actor }} · {{ formatTimestamp(item.recorded_at) }}</p>
              </li>
            </ol>
            <div v-if="history.nextAfter !== null">
              <Button variant="outline" size="sm" data-action="more-revisions" :disabled="history.phase === 'loading'" @click="taxonomy.loadMoreHistory()">加载更多修订</Button>
            </div>
          </section>
          </details>
        </template>
      </div>
    </DialogContent>
  </Dialog>
</template>
