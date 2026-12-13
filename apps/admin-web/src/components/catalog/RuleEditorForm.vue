<script setup lang="ts">
import { computed, ref } from 'vue'
import { LoaderCircle, Save, TriangleAlert } from '@lucide/vue'
import type { RuleConfiguration, RuleKind, TaxonomyRule } from '@/api/taxonomy'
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
const errors = ref<Partial<Record<'key' | 'name' | 'parent', string>>>({})
const publicVariables = computed(() => (props.variables ?? []).filter(name => !['match_prompt', 'exclude_prompt', 'examples'].includes(name)))
const ownVariable = computed(() => props.mode === 'edit' ? props.rule?.key ?? null : key.value.trim() || null)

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
    if (!KEY_PATTERN.test(key.value.trim())) {
      next.key = '稳定键以小写字母开头，只能用小写字母、数字和下划线，最多 64 个字符。'
    }
    if (kind.value === 'tag' && !parent.value) next.parent = '选择细标签所属的父分类。'
  }
  if (!name.value.trim()) next.name = '填写显示名。'
  errors.value = next
  if (next.key || next.name || next.parent) return

  const configuration: RuleConfiguration = {
    name: name.value.trim(),
    description: description.value.trim(),
    include_keywords: lines(includeKeywords.value),
    exclude_keywords: lines(excludeKeywords.value),
    match_prompt: matchPrompt.value.trim(),
    exclude_prompt: excludePrompt.value.trim(),
    positive_examples: lines(positive.value),
    negative_examples: lines(negative.value),
    active: active.value,
  }
  if (props.mode === 'edit') {
    emit('submit', { configuration })
    return
  }
  emit('submit', {
    kind: kind.value,
    key: key.value.trim(),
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
        <p class="text-xs text-muted-foreground">创建后不可修改；分类与标签共用同一命名空间。</p>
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
      <dd class="col-span-2 text-xs text-muted-foreground">稳定键和父分类创建后不可修改；不再使用时请停用，而不是删除。</dd>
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
    <div class="grid gap-3 sm:grid-cols-2">
      <div class="grid gap-1.5">
        <Label for="rule-include-keywords">纳入关键词（每行一条，任一命中）</Label>
        <textarea id="rule-include-keywords" v-model="includeKeywords" rows="3" :class="area" />
      </div>
      <div class="grid gap-1.5">
        <Label for="rule-exclude-keywords">排除关键词（每行一条）</Label>
        <textarea id="rule-exclude-keywords" v-model="excludeKeywords" rows="3" :class="area" />
      </div>
    </div>
    <p class="text-xs text-muted-foreground">
      本地确定性匹配只读原组名称/说明和明确关联模型；排除词与纳入词同时命中时标为待核对。关键词只生成建议，不自动确认或改变入库范围。
    </p>
    <div class="grid gap-3 sm:grid-cols-2">
      <div class="grid gap-1.5">
        <Label for="rule-match">匹配提示词</Label>
        <textarea id="rule-match" v-model="matchPrompt" rows="3" :class="area" />
      </div>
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
    <p class="text-xs text-muted-foreground">
      可用模板变量：
      <code v-for="name in publicVariables" :key="name" class="ml-1 rounded border px-1">{{ token(name) }}</code>
      <code v-if="ownVariable" class="ml-1 rounded border px-1">{{ token(ownVariable) }}</code>
      <span v-else>新增后也可用本规则稳定键。</span>
      服务端拒绝未声明变量。提示词与例子用于人工审阅/后续提供者，本地匹配仅使用上面的关键词。
    </p>
    <div class="flex items-center gap-2">
      <Checkbox id="rule-active" v-model="active" aria-label="启用这条规则" />
      <Label for="rule-active">启用（停用后不再参与新分析，历史确认保留）</Label>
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
