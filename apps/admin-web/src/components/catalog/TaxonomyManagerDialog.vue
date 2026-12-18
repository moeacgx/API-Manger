<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { LoaderCircle, Plus, Power, Save, SquarePen, TriangleAlert } from '@lucide/vue'
import { setTagAgent, type RuleConfiguration, type RuleKind, type TaxonomyRule } from '@/api/taxonomy'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Dialog, DialogClose, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import type { useTaxonomy } from '@/composables/useTaxonomy'
import { describeCatalogError } from '@/lib/catalog-error'
import { formatTimestamp } from '@/lib/catalog-format'
import RuleEditorForm from './RuleEditorForm.vue'
import StatusBadge from './StatusBadge.vue'

const props = defineProps<{ open: boolean; taxonomy: ReturnType<typeof useTaxonomy> }>()
const emit = defineEmits<{ 'update:open': [open: boolean] }>()
type Mode = { kind: 'list' } | { kind: 'create'; ruleKind: RuleKind; categoryKey?: string } | { kind: 'edit'; rule: TaxonomyRule }
const mode = ref<Mode>({ kind: 'list' })
const templateDraft = ref('')
const state = computed(() => props.taxonomy.overview.value)
const history = computed(() => props.taxonomy.history.value)
const failure = computed(() => props.taxonomy.failure.value)
const saving = computed(() => props.taxonomy.saving.value)
const variables = computed(() => state.value.data?.public_variables ?? [])
const switching = ref(false)
const switchError = ref('')
const sections = computed(() => {
  const all = props.taxonomy.rules.value
  return all.filter(rule => rule.kind === 'category').map(category => ({
    category,
    tags: all.filter(rule => rule.kind === 'tag' && rule.category_key === category.key),
  }))
})
const categoryKeys = computed(() => sections.value.filter(section => section.category.configuration.active).map(section => section.category.key))

watch(() => state.value.data?.policy.template, template => { templateDraft.value = template ?? '' }, { immediate: true })
watch(() => props.open, open => { if (!open) mode.value = { kind: 'list' } })

function errorFor(scope: string): string | null {
  const current = failure.value
  return current?.scope === scope ? describeCatalogError(current.error).detail : null
}
function editScope() {
  const current = mode.value
  return current.kind === 'edit' ? 'rule:' + current.rule.kind + ':' + current.rule.key : 'create'
}
function revisionName(key: string) {
  return props.taxonomy.rules.value.find(rule => rule.key === key)?.configuration.name ?? '历史配置'
}
function variableText(name: string) { return '{{' + name + '}}' }
async function submitForm(payload: { kind?: RuleKind; key?: string; categoryKey?: string | null; configuration: RuleConfiguration }) {
  const current = mode.value
  const result = current.kind === 'edit'
    ? await props.taxonomy.updateRule(current.rule, payload.configuration)
    : await props.taxonomy.createRule(payload.kind!, payload.key!, payload.categoryKey ?? null, payload.configuration)
  if (result.ok) mode.value = { kind: 'list' }
}
async function toggleAgent() {
  const current = state.value.data
  if (!current || switching.value || saving.value) return
  switching.value = true
  switchError.value = ''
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
</script>

<template>
  <Dialog :open="open" @update:open="value => emit('update:open', value)">
    <DialogContent class="w-[min(96vw,48rem)]">
      <div class="grid gap-5 p-5">
        <header class="flex items-start justify-between gap-3">
          <div>
            <DialogTitle>标签规则</DialogTitle>
            <DialogDescription>选择适用范围，再设置标签名称和匹配词。</DialogDescription>
          </div>
          <DialogClose as-child>
            <Button variant="ghost" size="sm">关闭</Button>
          </DialogClose>
        </header>
        <p
          v-if="state.phase === 'loading'"
          role="status"
          class="flex items-center gap-2 text-sm text-muted-foreground"
        >
          <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
          正在读取标签规则…
        </p>
        <Alert v-else-if="state.phase === 'error'" variant="destructive">
          <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
          <div class="grid gap-1">
            <AlertDescription>{{ describeCatalogError(state.error).detail }}</AlertDescription>
            <div>
              <Button variant="outline" size="sm" @click="taxonomy.loadOverview()">重新读取</Button>
            </div>
          </div>
        </Alert>
        <template v-if="state.phase === 'ready'">
          <section aria-labelledby="rules-title">
            <div class="flex flex-wrap items-center justify-between gap-2">
              <h3 id="rules-title" class="text-sm font-semibold">匹配规则</h3>
              <div v-if="mode.kind === 'list'" class="flex gap-2">
                <Button
                  variant="outline"
                  size="sm"
                  data-action="new-category"
                  @click="mode = { kind: 'create', ruleKind: 'category' }"
                >添加范围</Button>
                <Button
                  size="sm"
                  data-action="new-rule"
                  :disabled="!categoryKeys.length"
                  @click="mode = { kind: 'create', ruleKind: 'tag' }"
                >
                  <Plus aria-hidden="true" />
                  新增标签
                </Button>
              </div>
            </div>
            <div v-if="mode.kind !== 'list'" class="mt-3 rounded-md border p-4">
              <RuleEditorForm
                :key="editScope()"
                :mode="mode.kind"
                :rule="mode.kind === 'edit' ? mode.rule : undefined"
                :create-kind="mode.kind === 'create' ? mode.ruleKind : undefined"
                :initial-category="mode.kind === 'create' ? mode.categoryKey : undefined"
                :policy-version="taxonomy.policyVersion.value"
                :agent-enabled="!!state.data?.tag_agent_enabled"
                :rules="taxonomy.rules.value"
                :categories="categoryKeys"
                :variables="variables"
                :saving="saving"
                :error-text="errorFor(editScope())"
                @submit="submitForm"
                @cancel="mode = { kind: 'list' }"
              />
            </div>
            <p v-if="!sections.length && mode.kind === 'list'" class="mt-3 text-sm text-muted-foreground">先添加适用范围，例如 Codex、Claude，再为它添加标签。</p>
            <section
              v-for="section in mode.kind === 'list' ? sections : []"
              :key="section.category.key"
              class="mt-4 rounded-lg border"
            >
              <div class="flex flex-wrap items-center justify-between gap-2 rounded-t-lg bg-muted/40 px-3 py-2">
                <div class="flex items-center gap-2">
                  <h4 class="text-sm font-medium">{{ section.category.configuration.name }}</h4>
                  <StatusBadge v-if="!section.category.configuration.active" tone="neutral">已停用</StatusBadge>
                </div>
                <div class="flex items-center gap-1">
                  <Button
                    v-if="section.category.configuration.active"
                    variant="ghost"
                    size="sm"
                    :disabled="saving"
                    :aria-label="'添加 ' + section.category.configuration.name + ' 标签'"
                    @click="mode = { kind: 'create', ruleKind: 'tag', categoryKey: section.category.key }"
                  >
                    <Plus aria-hidden="true" />
                    添加标签
                  </Button>
                  <Button
                    variant="ghost"
                    size="sm"
                    :disabled="saving"
                    :aria-label="'编辑 ' + section.category.configuration.name"
                    :title="'编辑 ' + section.category.configuration.name"
                    @click="mode = { kind: 'edit', rule: section.category }"
                  >
                    <SquarePen aria-hidden="true" />
                  </Button>
                  <Button
                    v-if="section.category.configuration.active"
                    variant="ghost"
                    size="sm"
                    :disabled="saving"
                    :aria-label="'停用 ' + section.category.configuration.name"
                    :title="'停用 ' + section.category.configuration.name"
                    @click="taxonomy.deactivate(section.category)"
                  >
                    <Power aria-hidden="true" />
                  </Button>
                </div>
              </div>
              <p
                v-if="errorFor('rule:category:' + section.category.key)"
                role="alert"
                class="px-3 py-2 text-sm text-danger"
              >{{ errorFor('rule:category:' + section.category.key) }}</p>
              <p v-if="!section.tags.length" class="px-3 py-3 text-sm text-muted-foreground">还没有标签。</p>
              <ul class="divide-y">
                <li
                  v-for="rule in section.tags"
                  :key="rule.key"
                  class="flex flex-wrap items-center gap-2 px-3 py-3"
                >
                  <div class="min-w-0 flex-1">
                    <p class="break-words text-sm font-medium">{{ rule.configuration.name }}</p>
                    <p
                      v-if="rule.configuration.include_keywords.length"
                      class="mt-1 break-words text-xs text-muted-foreground"
                    >匹配 {{ rule.configuration.include_keywords.join('、') }}</p>
                    <p v-if="errorFor('rule:tag:' + rule.key)" role="alert" class="mt-1 text-xs text-danger">{{ errorFor('rule:tag:' + rule.key) }}</p>
                  </div>
                  <StatusBadge :tone="rule.configuration.active ? 'success' : 'neutral'">{{ rule.configuration.active ? '启用' : '已停用' }}</StatusBadge>
                  <Button
                    variant="ghost"
                    size="sm"
                    :aria-label="'编辑 ' + rule.configuration.name"
                    :title="'编辑 ' + rule.configuration.name"
                    :disabled="saving"
                    @click="mode = { kind: 'edit', rule }"
                  >
                    <SquarePen aria-hidden="true" />
                  </Button>
                  <Button
                    v-if="rule.configuration.active"
                    variant="ghost"
                    size="sm"
                    :aria-label="'停用 ' + rule.configuration.name"
                    :title="'停用 ' + rule.configuration.name"
                    :disabled="saving"
                    @click="taxonomy.deactivate(rule)"
                  >
                    <Power aria-hidden="true" />
                  </Button>
                </li>
              </ul>
            </section>
          </section>
          <details v-if="mode.kind === 'list'" class="space-y-4">
            <summary class="cursor-pointer text-sm font-medium">高级设置与历史</summary>
            <div class="flex items-center justify-between gap-3 rounded-lg bg-muted/40 p-3">
              <div>
                <h3 class="text-sm font-medium">智能判断</h3>
                <p class="text-xs text-muted-foreground">规则未命中或存在冲突时，由已配置的模型建议标签，采纳后生效。</p>
              </div>
              <Button
                type="button"
                size="sm"
                :variant="state.data?.tag_agent_enabled ? 'default' : 'outline'"
                role="switch"
                aria-label="智能判断"
                :aria-checked="!!state.data?.tag_agent_enabled"
                :disabled="saving || switching"
                @click="toggleAgent"
              >{{ switching ? '保存中…' : state.data?.tag_agent_enabled ? '已开启' : '已关闭' }}</Button>
            </div>
            <p v-if="switchError" role="alert" class="text-sm text-danger">{{ switchError }}</p>
            <section aria-labelledby="template-title" class="grid gap-2">
              <h3 id="template-title" class="text-sm font-semibold">公共模板</h3>
              <p class="text-xs text-muted-foreground">下列变量只读，填写模板时可以引用。</p>
              <p class="flex flex-wrap gap-1">
                <code v-for="name in variables" :key="name" class="rounded border bg-muted px-1.5 py-0.5 text-xs">{{ variableText(name) }}</code>
              </p>
              <textarea
                v-model="templateDraft"
                aria-label="公共模板"
                rows="5"
                class="w-full rounded-md border border-input bg-card px-3 py-2 text-sm focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
              />
              <p v-if="errorFor('template')" role="alert" class="text-sm text-danger">{{ errorFor('template') }}</p>
              <div class="flex justify-end">
                <Button
                  size="sm"
                  data-action="save-template"
                  :disabled="saving"
                  @click="taxonomy.updateTemplate(templateDraft)"
                >
                  <Save aria-hidden="true" />
                  保存公共模板
                </Button>
              </div>
            </section>
            <section aria-labelledby="history-title" class="grid gap-2">
              <h3 id="history-title" class="text-sm font-semibold">版本历史</h3>
              <p v-if="history.phase === 'ready' && !history.items.length" class="text-sm text-muted-foreground">还没有版本记录。</p>
              <ol v-if="history.items.length" class="divide-y border-l-2 pl-4">
                <li v-for="item in history.items" :key="item.revision" class="py-2 text-xs">
                  <p class="font-medium">修订 {{ item.revision }} · {{ revisionName(item.rule_key) }}</p>
                  <p class="text-muted-foreground">{{ item.actor }} · {{ formatTimestamp(item.recorded_at) }}</p>
                </li>
              </ol>
              <Button
                v-if="history.nextAfter !== null"
                variant="outline"
                size="sm"
                data-action="more-revisions"
                :disabled="history.phase === 'loading'"
                @click="taxonomy.loadMoreHistory()"
              >加载更多修订</Button>
            </section>
          </details>
        </template>
      </div>
    </DialogContent>
  </Dialog>
</template>
