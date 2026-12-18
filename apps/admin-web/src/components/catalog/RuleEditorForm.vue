<script setup lang="ts">
import { computed, ref, watch, onBeforeUnmount } from 'vue'
import { LoaderCircle, Save, TriangleAlert } from '@lucide/vue'
import { matchTag, type TagMatch, type GroupMatch, type RuleConfiguration, type RuleKind, type TaxonomyRule } from '@/api/taxonomy'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'

// 新增与编辑共用：稳定键和父分类只在新增时填写，编辑时只读（创建后不可改，停用代替删除）。
// 提示词里的 {{变量}} 由服务端校验；未知变量会以 422 返回，这里不替换也不静默留空。
const props = defineProps<{
  mode: 'create' | 'edit'
  rule?: TaxonomyRule
  /** 可选的父分类键（启用的一级分类）。 */
  categories?: string[]
  variables?: string[]
  saving?: boolean
  errorText?: string | null
  policyVersion?: number | null
  agentEnabled?: boolean
  rules?: TaxonomyRule[]
}>()

const emit = defineEmits<{
  submit: [
    payload: {
      kind?: RuleKind
      key?: string
      categoryKey?: string | null
      configuration: RuleConfiguration
    },
  ]
  cancel: []
}>()

const KEY_PATTERN = /^[a-z][a-z0-9_]{0,63}$/
const initial = props.rule?.configuration

const kind = ref<RuleKind>(props.rule?.kind ?? 'tag')
const key = ref('')
const parent = ref('')
const name = ref(initial?.name ?? '')
const description = ref(initial?.description ?? '')
const includeKeywords = ref((initial?.include_keywords ?? []).join('\n'))
const excludeKeywords = ref((initial?.exclude_keywords ?? []).join('\n'))
const matchPrompt = ref(initial?.match_prompt ?? '')
const excludePrompt = ref(initial?.exclude_prompt ?? '')
const positive = ref((initial?.positive_examples ?? []).join('\n'))
const negative = ref((initial?.negative_examples ?? []).join('\n'))
const active = ref(initial?.active ?? true)
const groupMode = ref(Boolean(initial?.group_match) || props.mode === 'create')
const scope = ref(initial?.group_match?.scope.join(', ') ?? '')
const field = ref<GroupMatch['field']>(initial?.group_match?.field ?? 'both')
const modeChoice = ref<GroupMatch['mode']>(initial?.group_match?.mode ?? 'any')
const priority = ref(initial?.group_match?.priority ?? 50)
const previewName = ref('')
const previewDescription = ref('')
const previewResult = ref<TagMatch | null>(null)
const previewError = ref('')
const checking = ref(false)
const usingGroups = computed(() => kind.value === 'tag' && groupMode.value)
const stableKey = computed(() => props.rule?.key ?? key.value.trim().toLowerCase().replaceAll('-', '_'))
const title = computed(() => name.value.trim())
let pending: AbortController | undefined
function invalidate() {
  pending?.abort()
  checking.value = false
  previewResult.value = null
  previewError.value = ''
}
watch([kind, parent, key, name, groupMode, scope, field, modeChoice, priority, includeKeywords,
  excludeKeywords, matchPrompt, excludePrompt, positive, negative, description, active, previewName, previewDescription,
  () => props.policyVersion, () => props.agentEnabled], invalidate, { flush: 'sync' })
onBeforeUnmount(invalidate)
function keywords(text: string) {
  return text.split(/[,，、;；\n]+/).map(v => v.trim()).filter(Boolean)
}
function configurationDraft(): RuleConfiguration {
  const split = usingGroups.value ? keywords : lines
  return {
    name: title.value, description: description.value.trim(),
    include_keywords: split(includeKeywords.value), exclude_keywords: split(excludeKeywords.value),
    match_prompt: matchPrompt.value.trim(), exclude_prompt: excludePrompt.value.trim(),
    positive_examples: lines(positive.value), negative_examples: lines(negative.value), active: active.value,
    ...(usingGroups.value && keywords(includeKeywords.value).length ? { group_match: {
      scope: keywords(scope.value), field: field.value, mode: modeChoice.value, priority: Number(priority.value),
    } } : {}),
  }
}
function example(type: 'basic' | 'value') {
  const tag = `codex-${type}`
  if (props.mode === 'create') {
    key.value = tag
    name.value = tag
    parent.value = props.categories?.find(item => item === 'codex') ?? ''
    scope.value = 'codex'
    includeKeywords.value = type === 'basic' ? 'basic,基础,入门' : 'value,性价比,经济,平价'
    excludeKeywords.value = type === 'basic' ? '非基础,不含基础' : '非经济,非平价'
    matchPrompt.value = type === 'basic' ? '适合入门和日常补全的基础线路' : '强调性价比和使用成本的线路'
  }
  previewName.value = 'codex-bak'
  previewDescription.value = type === 'basic' ? '基础档，日常补全' : '适合长期使用，优先控制开销'
}
async function tryMatch() {
  invalidate()
  const parentKey = props.rule?.category_key ?? parent.value
  if (!props.policyVersion || !parentKey || !previewName.value.trim() || !KEY_PATTERN.test(stableKey.value)
    || !keywords(includeKeywords.value).length || !title.value || !active.value) {
    previewError.value = '请填写标签、父分类、匹配词和试填组名，并启用规则。'
    return
  }
  const controller = new AbortController()
  pending = controller
  checking.value = true
  try {
    const result = await matchTag({
      expected_policy_version: props.policyVersion,
      name: previewName.value.trim(), description: previewDescription.value.trim(),
      draft: { kind: 'tag', key: stableKey.value, category_key: parentKey,
        version: props.rule?.version ?? 1, configuration: configurationDraft() },
    }, controller.signal)
    if (!controller.signal.aborted) previewResult.value = result
  } catch {
    if (!controller.signal.aborted) previewError.value = '匹配失败，请检查规则或刷新配置。'
  } finally {
    if (!controller.signal.aborted) checking.value = false
  }
}
function matchLabel(code: string) {
  return code === stableKey.value ? title.value : props.rules?.find(rule => rule.key === code)?.configuration.name ?? code
}
const errors = ref<Partial<Record<'key' | 'name' | 'parent', string>>>({})
const publicVariables = computed(() => (props.variables ?? []).filter(name => !['match_prompt', 'exclude_prompt', 'examples'].includes(name)))
const ownVariable = computed(() => stableKey.value || null)

function lines(text: string): string[] {
  return text
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line !== '')
}

function token(name: string): string {
  return `{{${name}}}`
}

function submit() {
  if (props.saving) return
  const next: typeof errors.value = {}
  if (props.mode === 'create') {
    if (!KEY_PATTERN.test(stableKey.value)) {
      next.key = '使用小写字母开头，支持数字、短横线和下划线，最多 64 个字符。'
    }
    if (kind.value === 'tag' && !parent.value) next.parent = '选择细标签所属的父分类。'
  }
  if (!title.value) next.name = '填写显示名。'
  errors.value = next
  if (next.key || next.name || next.parent) return

  if (usingGroups.value && !keywords(includeKeywords.value).length) {
    previewError.value = '请填写匹配词，或关闭分组匹配。'
    return
  }
  const configuration = configurationDraft()
  if (props.mode === 'edit') {
    emit('submit', { configuration })
    return
  }
  emit('submit', {
    kind: kind.value,
    key: stableKey.value,
    categoryKey: kind.value === 'tag' ? parent.value : null,
    configuration,
  })
}

const area =
  'w-full rounded-md border border-input bg-card px-3 py-2 text-sm focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring'
</script>

<template>
  <form class="grid gap-4" :aria-label="mode === 'create' ? '新增分类规则' : '编辑分类规则'" @submit.prevent="submit">
    <Alert v-if="errorText" variant="destructive">
      <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
      <AlertDescription>{{ errorText }}</AlertDescription>
    </Alert>

    <template v-if="mode === 'create'">
      <fieldset class="flex flex-wrap gap-4">
        <legend class="mb-1 text-sm font-medium">规则类型</legend>
        <label class="inline-flex min-h-9 items-center gap-2 text-sm">
          <input v-model="kind" type="radio" name="rule-kind" value="tag" /> 细标签
        </label>
        <label class="inline-flex min-h-9 items-center gap-2 text-sm">
          <input v-model="kind" type="radio" name="rule-kind" value="category" /> 一级分类
        </label>
      </fieldset>
      <div class="grid gap-1.5">
        <Label for="rule-key">稳定键</Label>
        <Input id="rule-key" v-model="key" autocomplete="off" spellcheck="false" :aria-invalid="errors.key ? 'true' : undefined" />
        <p class="text-xs text-muted-foreground">例如 codex-basic，短横线会转为下划线保存。</p>
        <p v-if="errors.key" class="text-sm text-danger">{{ errors.key }}</p>
      </div>
      <div v-if="kind === 'tag'" class="grid gap-1.5">
        <Label for="rule-parent">父分类</Label>
        <select id="rule-parent" v-model="parent" :class="area">
          <option value="">请选择</option>
          <option v-for="category in categories" :key="category" :value="category">{{ category }}</option>
        </select>
        <p v-if="errors.parent" class="text-sm text-danger">{{ errors.parent }}</p>
      </div>
    </template>
    <dl v-else class="grid grid-cols-[minmax(0,6rem)_minmax(0,1fr)] gap-x-3 gap-y-1 text-sm">
      <dt class="text-muted-foreground">稳定键</dt>
      <dd><code>{{ rule?.key }}</code></dd>
      <dt class="text-muted-foreground">父分类</dt>
      <dd><code v-if="rule?.category_key">{{ rule.category_key }}</code><span v-else>无（一级分类）</span></dd>
      <dd class="col-span-2 text-xs text-muted-foreground">稳定键和父分类不可修改。</dd>
    </dl>

    <div class="grid gap-1.5">
      <Label for="rule-name">显示名</Label>
      <Input id="rule-name" v-model="name" autocomplete="off" :aria-invalid="errors.name ? 'true' : undefined" />
      <p v-if="errors.name" class="text-sm text-danger">{{ errors.name }}</p>
    </div>
    <div class="grid gap-1.5">
      <Label for="rule-description">说明</Label>
      <Input id="rule-description" v-model="description" autocomplete="off" />
    </div>
    <label v-if="kind === 'tag'" class="flex items-center gap-2 text-sm">
      <input v-model="groupMode" type="checkbox" /> 按分组名称和描述匹配
    </label>
    <div v-if="usingGroups" class="grid gap-3 sm:grid-cols-2">
      <div v-if="mode === 'create'" class="flex flex-wrap items-center gap-2 sm:col-span-2">
        <span class="text-xs text-muted-foreground">套用示例</span>
        <Button type="button" size="sm" variant="outline" @click="example('basic')">codex-basic</Button>
        <Button type="button" size="sm" variant="outline" @click="example('value')">codex-value</Button>
      </div>
      <label class="grid gap-1 text-sm">适用范围<Input v-model="scope" placeholder="如 codex，留空匹配全部" /></label>
      <label class="grid gap-1 text-sm">优先级（数值大者优先）<input v-model.number="priority" type="number" min="1" max="100" required :class="area" /></label>
      <label class="grid gap-1 text-sm">检查字段<select v-model="field" :class="area"><option value="both">名称和描述</option><option value="name">仅名称</option><option value="desc">仅描述</option></select></label>
      <label class="grid gap-1 text-sm">命中方式<select v-model="modeChoice" :class="area"><option value="any">任一词命中</option><option value="all">全部词命中</option></select></label>
    </div>
    <div class="grid gap-3 sm:grid-cols-2">
      <div class="grid gap-1.5">
        <Label for="rule-include-keywords">{{ usingGroups ? '匹配词（逗号或换行分隔）' : '纳入关键词（每行一条，任一命中）' }}</Label>
        <textarea id="rule-include-keywords" v-model="includeKeywords" rows="3" :class="area" />
      </div>
      <div class="grid gap-1.5">
        <Label for="rule-exclude-keywords">{{ usingGroups ? '排除词（名称或描述命中即跳过）' : '排除关键词（每行一条）' }}</Label>
        <textarea id="rule-exclude-keywords" v-model="excludeKeywords" rows="3" :class="area" />
      </div>
    </div>
    <div v-if="usingGroups" class="grid gap-3 rounded-lg border bg-muted/25 p-3 text-sm">
      <h3 class="font-semibold">试匹配</h3>
      <Input v-model="previewName" aria-label="试填组名" placeholder="分组名称" />
      <Input v-model="previewDescription" aria-label="试填描述" placeholder="分组描述" />
      <div class="flex flex-wrap items-center gap-2">
        <Button type="button" size="sm" :disabled="checking || saving" @click="tryMatch">{{ checking ? '匹配中…' : '试匹配' }}</Button>
        <span class="text-xs text-muted-foreground">{{ agentEnabled ? '未命中或同优先级冲突时，将组名、描述和候选规则交给 Agent。' : 'Agent 兜底已关闭' }}</span>
      </div>
      <p v-if="previewError" role="alert" class="text-destructive">{{ previewError }}</p>
      <p v-if="previewResult" role="status">
        <strong>{{ previewResult.tag ? matchLabel(previewResult.tag) : previewResult.suggestion ? `Agent 建议 ${matchLabel(previewResult.suggestion)}` : '待判断' }}</strong>
        · {{ previewResult.reason }}{{ previewResult.agent === 'unavailable' ? ' · Agent 暂不可用' : '' }}
      </p>
    </div>
    <div class="grid gap-3">
      <div class="grid gap-1.5">
        <Label for="rule-match">{{ usingGroups ? 'Agent 判断依据' : '匹配提示词' }}</Label>
        <textarea id="rule-match" v-model="matchPrompt" rows="3" :class="area" />
      </div>
    </div>
    <details class="space-y-3">
      <summary class="cursor-pointer text-sm font-medium">高级提示词与示例</summary>
      <div class="grid gap-3 sm:grid-cols-2">
      <div class="grid gap-1.5">
        <Label for="rule-exclude">排除条件</Label>
        <textarea id="rule-exclude" v-model="excludePrompt" rows="3" :class="area" />
      </div>
      <div class="grid gap-1.5">
        <Label for="rule-positive">正例（每行一条）</Label>
        <textarea id="rule-positive" v-model="positive" rows="3" :class="area" />
      </div>
      <div class="grid gap-1.5">
        <Label for="rule-negative">反例（每行一条）</Label>
        <textarea id="rule-negative" v-model="negative" rows="3" :class="area" />
      </div>
    </div>
      <p class="text-xs text-muted-foreground">模板变量
        <code v-for="variable in publicVariables" :key="variable" class="ml-1 rounded bg-muted px-1">{{ token(variable) }}</code>
        <code v-if="ownVariable" class="ml-1 rounded bg-muted px-1">{{ token(ownVariable) }}</code>
      </p>
    </details>
    <div class="flex items-center gap-2">
      <Checkbox id="rule-active" v-model="active" aria-label="启用这条规则" />
      <Label for="rule-active">启用这条规则</Label>
    </div>

    <div class="flex flex-wrap justify-end gap-2">
      <Button type="button" variant="ghost" size="sm" :disabled="saving" @click="emit('cancel')">取消</Button>
      <Button type="submit" size="sm" :disabled="saving">
        <LoaderCircle v-if="saving" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
        <Save v-else aria-hidden="true" />
        {{ saving ? '保存中' : '保存规则' }}
      </Button>
    </div>
  </form>
</template>
