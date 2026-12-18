<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import { ArrowLeft, ArrowRight, LoaderCircle, Save, TriangleAlert } from '@lucide/vue'
import { matchTag, type GroupMatch, type RuleConfiguration, type RuleKind, type TagMatch, type TaxonomyRule } from '@/api/taxonomy'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { useCatalogRuleLabel } from '@/lib/catalog-rule-labels'

const ruleLabel = useCatalogRuleLabel()

const props = defineProps<{
  mode: 'create' | 'edit'
  createKind?: RuleKind
  initialCategory?: string
  rule?: TaxonomyRule
  categories?: string[]
  variables?: string[]
  saving?: boolean
  errorText?: string | null
  policyVersion?: number | null
  agentEnabled?: boolean
  rules?: TaxonomyRule[]
}>()
const emit = defineEmits<{
  submit: [payload: { kind?: RuleKind; key?: string; categoryKey?: string | null; configuration: RuleConfiguration }]
  cancel: []
}>()

const initial = props.rule?.configuration
const kind = props.rule?.kind ?? props.createKind ?? 'tag'
// 每份草稿只生成一次内部标识，保存失败后重试仍使用同一标识。
const ruleId = props.rule?.key ?? 'r_' + crypto.randomUUID().replaceAll('-', '')
const parent = ref(props.rule?.category_key ?? props.initialCategory ?? '')
const step = ref(kind === 'tag' && props.mode === 'create' && !parent.value ? 0 : 1)
const name = ref(initial?.name ?? '')
const description = ref(initial?.description ?? '')
const includeKeywords = ref((initial?.include_keywords ?? []).join('\n'))
const excludeKeywords = ref((initial?.exclude_keywords ?? []).join('\n'))
const matchPrompt = ref(initial?.match_prompt ?? '')
const excludePrompt = ref(initial?.exclude_prompt ?? '')
const positive = ref((initial?.positive_examples ?? []).join('\n'))
const negative = ref((initial?.negative_examples ?? []).join('\n'))
const active = ref(initial?.active ?? true)
// 编辑历史规则时保留原匹配方式，避免仅改名称就改变规则语义。
const groupMode = ref(Boolean(initial?.group_match) || props.mode === 'create')
const scope = ref(initial?.group_match?.scope.join('\n') ?? '')
const field = ref<GroupMatch['field']>(initial?.group_match?.field ?? 'both')
const modeChoice = ref<GroupMatch['mode']>(initial?.group_match?.mode ?? 'any')
const priority = ref(initial?.group_match?.priority ?? 50)
const usingGroups = computed(() => kind === 'tag' && groupMode.value)
const matchHint = computed(() => {
  if (kind === 'category') return '填写能识别这个范围的关键词，每行一个。'
  if (!usingGroups.value) return '沿用现有匹配方式，每行一个词。可在更多条件中调整。'
  const target = { both: '名称和描述', name: '名称', desc: '描述' }[field.value]
  return '在所选范围内检查分组' + target + '，' + (modeChoice.value === 'all' ? '全部词命中时匹配。' : '任一词命中即可。')
})
const title = computed(() => name.value.trim())
const errors = ref<Partial<Record<'parent' | 'name' | 'keywords', string>>>({})
const categoryOptions = computed(() => {
  const rules = props.rules?.filter(rule => rule.kind === 'category' && (rule.configuration.active || rule.key === parent.value)) ?? []
  if (rules.length) return rules.map(rule => ({ key: rule.key, name: rule.configuration.name }))
  return (props.categories ?? []).map(key => ({ key, name: ruleLabel(key, '其他范围') }))
})
const categoryName = computed(() => categoryOptions.value.find(item => item.key === parent.value)?.name ?? ruleLabel(parent.value, '原适用范围'))
const formLabel = computed(() => (props.mode === 'edit' ? '编辑' : '新增') + (kind === 'tag' ? '标签' : '范围'))
const publicVariables = computed(() => (props.variables ?? []).filter(value => !['match_prompt', 'exclude_prompt', 'examples', ruleId].includes(value)))
const previewName = ref('')
const previewDescription = ref('')
const previewResult = ref<TagMatch | null>(null)
const previewError = ref('')
const checking = ref(false)
let pending: AbortController | undefined

function invalidate() {
  pending?.abort()
  checking.value = false
  previewResult.value = null
  previewError.value = ''
}
watch([parent, name, description, includeKeywords, excludeKeywords, matchPrompt, excludePrompt, positive,
  negative, active, groupMode, scope, field, modeChoice, priority, previewName, previewDescription,
  () => props.policyVersion, () => props.agentEnabled], invalidate, { flush: 'sync' })
onBeforeUnmount(invalidate)

function lines(text: string) {
  return text.split('\n').map(value => value.trim()).filter(Boolean)
}
function keywords(text: string) {
  return text.split(/[,，、;；\n]+/).map(value => value.trim()).filter(Boolean)
}
function configurationDraft(): RuleConfiguration {
  const split = usingGroups.value ? keywords : lines
  return {
    name: title.value,
    description: description.value.trim(),
    include_keywords: split(includeKeywords.value),
    exclude_keywords: split(excludeKeywords.value),
    match_prompt: matchPrompt.value.trim(),
    exclude_prompt: excludePrompt.value.trim(),
    positive_examples: lines(positive.value),
    negative_examples: lines(negative.value),
    active: active.value,
    ...(usingGroups.value && keywords(includeKeywords.value).length ? { group_match: {
      scope: keywords(scope.value), field: field.value, mode: modeChoice.value, priority: Number(priority.value),
    } } : {}),
  }
}
function validate() {
  const next: typeof errors.value = {}
  if (kind === 'tag' && !parent.value) next.parent = '请选择适用范围。'
  if (!title.value) next.name = kind === 'tag' ? '请填写标签名称。' : '请填写范围名称。'
  if (usingGroups.value && !keywords(includeKeywords.value).length) next.keywords = '请填写至少一个匹配词。'
  errors.value = next
  return Object.keys(next).length === 0
}
function chooseCategory(key: string) {
  parent.value = key
  errors.value = {}
  step.value = 1
}
function advance() {
  if (props.saving) return
  if (step.value === 0) {
    errors.value = { parent: '请选择适用范围。' }
    return
  }
  if (!validate()) {
    step.value = 1
    return
  }
  if (step.value === 1) {
    step.value = 2
    return
  }
  const configuration = configurationDraft()
  emit('submit', props.mode === 'edit' ? { configuration } : {
    kind, key: ruleId, categoryKey: kind === 'tag' ? parent.value : null, configuration,
  })
}
async function tryMatch() {
  invalidate()
  if (!props.policyVersion || !previewName.value.trim() || !active.value || !validate()) {
    previewError.value = '请填写试用分组名称，并确认规则已启用、配置已读取。'
    return
  }
  const controller = new AbortController()
  pending = controller
  checking.value = true
  try {
    const result = await matchTag({
      expected_policy_version: props.policyVersion,
      name: previewName.value.trim(), description: previewDescription.value.trim(),
      draft: { kind: 'tag', key: ruleId, category_key: parent.value,
        version: props.rule?.version ?? 1, configuration: configurationDraft() },
    }, controller.signal)
    if (!controller.signal.aborted) previewResult.value = result
  } catch {
    if (!controller.signal.aborted) previewError.value = '暂时无法试匹配，请稍后重试。'
  } finally {
    if (!controller.signal.aborted) checking.value = false
  }
}
function matchLabel(code: string) {
  return code === ruleId ? title.value : props.rules?.find(rule => rule.key === code)?.configuration.name ?? '其他标签'
}
function token(value: string) { return '{{' + value + '}}' }
const area = 'w-full rounded-md border border-input bg-card px-3 py-2 text-sm focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring'
</script>

<template>
  <form class="grid gap-4" :aria-label="formLabel" @submit.prevent="advance">
    <Alert v-if="errorText" variant="destructive">
      <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
      <AlertDescription>{{ errorText }}</AlertDescription>
    </Alert>
    <ol class="flex flex-wrap gap-x-4 gap-y-1 text-sm text-muted-foreground" aria-label="填写进度">
      <li
        v-if="kind === 'tag'"
        :aria-current="step === 0 ? 'step' : undefined"
        :class="step === 0 ? 'font-medium text-primary' : ''"
      >选择范围</li>
      <li :aria-current="step === 1 ? 'step' : undefined" :class="step === 1 ? 'font-medium text-primary' : ''">{{ kind === 'tag' ? '填写标签' : '填写范围' }}</li>
      <li :aria-current="step === 2 ? 'step' : undefined" :class="step === 2 ? 'font-medium text-primary' : ''">确认规则</li>
    </ol>
    <section v-if="step === 0" class="grid gap-3" aria-label="选择适用范围">
      <h4 class="font-medium">这个标签用于哪个范围？</h4>
      <div class="flex flex-wrap gap-2">
        <Button
          v-for="category in categoryOptions.filter(item => rules?.find(rule => rule.key === item.key)?.configuration.active !== false)"
          :key="category.key"
          type="button"
          variant="outline"
          :disabled="saving"
          :data-category="category.key"
          @click="chooseCategory(category.key)"
        >{{ category.name }}</Button>
      </div>
      <p v-if="!categoryOptions.length" class="text-sm text-muted-foreground">请返回列表，先添加一个适用范围。</p>
      <p v-if="errors.parent" role="alert" class="text-sm text-danger">{{ errors.parent }}</p>
    </section>
    <template v-if="step === 1">
      <div
        v-if="kind === 'tag'"
        class="flex items-center justify-between gap-2 rounded-md bg-muted/40 px-3 py-2 text-sm"
      >
        <span>
          适用范围
          <strong>{{ categoryName }}</strong>
        </span>
        <Button
          v-if="mode === 'create'"
          type="button"
          variant="ghost"
          size="sm"
          :disabled="saving"
          @click="step = 0"
        >重新选择</Button>
      </div>
      <div class="grid gap-1.5">
        <Label for="rule-name">{{ kind === 'tag' ? '标签名称' : '范围名称' }}</Label>
        <Input
          id="rule-name"
          v-model="name"
          maxlength="200"
          autocomplete="off"
          :placeholder="kind === 'tag' ? '例如 Pro、福利、稳定' : '例如 Codex、Claude'"
          :aria-invalid="errors.name ? 'true' : undefined"
        />
        <p v-if="errors.name" role="alert" class="text-sm text-danger">{{ errors.name }}</p>
      </div>
      <div class="grid gap-1.5">
        <Label for="rule-include-keywords">匹配词</Label>
        <textarea
          id="rule-include-keywords"
          v-model="includeKeywords"
          rows="3"
          :class="area"
          placeholder="例如 pro、专业版，每行一个"
          :aria-invalid="errors.keywords ? 'true' : undefined"
        />
        <p class="text-xs text-muted-foreground">{{ matchHint }}</p>
        <p v-if="errors.keywords" role="alert" class="text-sm text-danger">{{ errors.keywords }}</p>
      </div>
      <details class="space-y-3 rounded-md border p-3">
        <summary class="cursor-pointer text-sm font-medium">更多条件</summary>
        <div class="grid gap-1.5">
          <Label for="rule-description">说明</Label>
          <Input id="rule-description" v-model="description" />
        </div>
        <div class="grid gap-1.5">
          <Label for="rule-exclude-keywords">排除词</Label>
          <textarea
            id="rule-exclude-keywords"
            v-model="excludeKeywords"
            rows="2"
            :class="area"
            placeholder="命中这些词时跳过"
          />
        </div>
        <label v-if="kind === 'tag'" class="flex items-center gap-2 text-sm">
          <input v-model="groupMode" type="checkbox" />
          自动匹配分组
        </label>
        <div v-if="usingGroups" class="grid gap-3 sm:grid-cols-2">
          <label class="grid gap-1 text-sm">
            检查字段
            <select v-model="field" :class="area">
              <option value="both">名称和描述</option>
              <option value="name">仅名称</option>
              <option value="desc">仅描述</option>
            </select>
          </label>
          <label class="grid gap-1 text-sm">
            命中方式
            <select v-model="modeChoice" :class="area">
              <option value="any">任一词命中</option>
              <option value="all">全部词命中</option>
            </select>
          </label>
          <label class="grid gap-1 text-sm">
            额外限定词
            <Input v-model="scope" placeholder="可留空，每行或逗号分隔" />
          </label>
          <label class="grid gap-1 text-sm">
            优先级
            <input v-model.number="priority" type="number" min="1" max="100" required :class="area" />
          </label>
        </div>
        <div class="grid gap-1.5">
          <Label for="rule-match">智能判断提示</Label>
          <textarea id="rule-match" v-model="matchPrompt" rows="2" :class="area" />
        </div>
        <div class="grid gap-1.5">
          <Label for="rule-exclude">智能判断排除条件</Label>
          <textarea id="rule-exclude" v-model="excludePrompt" rows="2" :class="area" />
        </div>
        <div class="grid gap-3 sm:grid-cols-2">
          <div class="grid gap-1.5">
            <Label for="rule-positive">正例（每行一条）</Label>
            <textarea id="rule-positive" v-model="positive" rows="2" :class="area" />
          </div>
          <div class="grid gap-1.5">
            <Label for="rule-negative">反例（每行一条）</Label>
            <textarea id="rule-negative" v-model="negative" rows="2" :class="area" />
          </div>
        </div>
        <p v-if="publicVariables.length" class="text-xs text-muted-foreground">
          可用变量
          <code v-for="variable in publicVariables" :key="variable" class="ml-1 rounded bg-muted px-1">{{ token(variable) }}</code>
        </p>
      </details>
      <div class="flex items-center gap-2">
        <Checkbox id="rule-active" v-model="active" aria-label="启用这条规则" />
        <Label for="rule-active">启用这条规则</Label>
      </div>
    </template>
    <template v-if="step === 2">
      <dl class="grid gap-2 rounded-md border p-3 text-sm">
        <div v-if="kind === 'tag'">
          <dt class="text-muted-foreground">适用范围</dt>
          <dd>{{ categoryName }}</dd>
        </div>
        <div>
          <dt class="text-muted-foreground">{{ kind === 'tag' ? '标签名称' : '范围名称' }}</dt>
          <dd>{{ title }}</dd>
        </div>
        <div>
          <dt class="text-muted-foreground">匹配词</dt>
          <dd class="break-words">{{ configurationDraft().include_keywords.join('、') || '未设置' }}</dd>
        </div>
        <div v-if="excludeKeywords.trim()">
          <dt class="text-muted-foreground">排除词</dt>
          <dd class="break-words">{{ configurationDraft().exclude_keywords.join('、') }}</dd>
        </div>
        <div>
          <dt class="text-muted-foreground">状态</dt>
          <dd>{{ active ? '启用' : '已停用' }}</dd>
        </div>
      </dl>
      <section v-if="usingGroups" class="grid gap-3 rounded-md bg-muted/25 p-3 text-sm" aria-label="试匹配">
        <h4 class="font-medium">试一个分组</h4>
        <Input v-model="previewName" aria-label="试填组名" placeholder="分组名称，例如 Pro 专线" />
        <Input v-model="previewDescription" aria-label="试填描述" placeholder="分组描述，可留空" />
        <div>
          <Button
            type="button"
            variant="outline"
            size="sm"
            :disabled="checking || saving || !policyVersion || !active"
            @click="tryMatch"
          >{{ checking ? '匹配中…' : '试匹配' }}</Button>
        </div>
        <p v-if="previewError" role="alert" class="text-danger">{{ previewError }}</p>
        <p v-if="previewResult" role="status">
          <strong>{{ previewResult.tag ? matchLabel(previewResult.tag) : previewResult.suggestion ? '智能建议 ' + matchLabel(previewResult.suggestion) : '待判断' }}</strong>
          ·
          {{ previewResult.reason }}
        </p>
      </section>
    </template>
    <div class="flex flex-wrap justify-end gap-2">
      <Button type="button" variant="ghost" size="sm" :disabled="saving" @click="emit('cancel')">取消</Button>
      <Button
        v-if="step === 2"
        type="button"
        variant="outline"
        size="sm"
        :disabled="saving"
        data-action="previous-step"
        @click="step = 1"
      >
        <ArrowLeft aria-hidden="true" />
        返回修改
      </Button>
      <Button
        v-if="step > 0"
        type="submit"
        size="sm"
        :disabled="saving"
        :data-action="step === 2 ? 'save-rule' : 'next-step'"
      >
        <LoaderCircle v-if="saving" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
        <Save v-else-if="step === 2" aria-hidden="true" />
        <ArrowRight v-else aria-hidden="true" />
        {{ saving ? '保存中' : step === 2 ? '保存规则' : '下一步' }}
      </Button>
    </div>
  </form>
</template>
