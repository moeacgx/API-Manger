<script setup lang="ts">
import { useCatalogRuleLabel } from '@/lib/catalog-rule-labels'
import { computed, ref, shallowRef, watch } from 'vue'
import {
  CircleCheck,
  CircleHelp,
  CircleMinus,
  CircleSlash,
  Hand,
  LoaderCircle,
  RefreshCw,
  Save,
  TriangleAlert,
} from '@lucide/vue'
import { CatalogApiError, isUsableVersion } from '@/api/catalog'
import type { GroupInfo, TagItem, TagSuggestion, TagVerdict } from '@/api/catalog'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { describeCatalogError } from '@/lib/catalog-error'
import { formatConfidence, latestSuggestions } from '@/lib/catalog-format'
import StatusBadge from './StatusBadge.vue'

const ruleLabel = useCatalogRuleLabel()

const props = defineProps<{
  group: GroupInfo
  categories: string[]
  tags: TagItem[]
  saving?: boolean
  /** 最近一次保存这个分组失败的原因；409 在这里原地说明，不自动重试。 */
  error?: unknown
  /** 详情正在后台重新读取。 */
  refreshing?: boolean
  /** 重新读取失败的原因。 */
  refreshError?: unknown
}>()

const emit = defineEmits<{
  save: [payload: { categoryKey: string | null; tagKeys: string[]; expectedVersion: number }]
  cancel: []
  reload: []
}>()

// 草稿基线：编辑器打开时对分组做一次快照（分类、已确认标签、建议、版本）。
// 之后详情被刷新、props.group 换成新版本，都不会改动这份快照和草稿；
// 只有管理员显式点击“以最新版本重新编辑”才会换基线。
interface Snapshot {
  category: string | null
  confirmed: string[]
  suggestions: TagSuggestion[]
  version: number | null
}

function takeSnapshot(group: GroupInfo): Snapshot {
  return {
    category: group.category_key ?? null,
    confirmed: [...group.confirmed_tag_keys],
    suggestions: group.suggested_tag_keys.map((suggestion) => ({ ...suggestion })),
    version: group.version ?? null,
  }
}

const base = shallowRef<Snapshot>(takeSnapshot(props.group))
const draftCategory = ref<string | null>(base.value.category)
const selected = ref<string[]>([...base.value.confirmed])

interface ReferenceDraft {
  category: string | null
  tagKeys: string[]
  version: number | null
}

/** 冲突或换基线后留下供参考的旧草稿；只读展示，不会被自动提交。 */
const referenceDraft = ref<ReferenceDraft | null>(null)
const conflict = ref<CatalogApiError | null>(null)
const awaitingReload = ref(false)
const reloaded = ref(false)

const latest = computed(() => latestSuggestions(base.value.suggestions))
const tagNames = computed(() => new Map(props.tags.map((tag) => [tag.key, tag.name])))

function tagLabel(key: string): string {
  return tagNames.value.get(key) ?? ruleLabel(key, '标签名称暂不可用')
}

const categoryOptions = computed(() => {
  const seen = new Set<string>()
  const result: string[] = []
  for (const key of [base.value.category, ...props.categories]) {
    if (!key || seen.has(key)) continue
    seen.add(key)
    result.push(key)
  }
  return result
})

interface TagOption {
  key: string
  name: string
  active: boolean
  /** 标签目录里查不到这个已确认的键。 */
  missing: boolean
}

// 当前用途下所有启用的标签都可选；已确认但已停用的标签保留在列表里，
// 可保持或移除，移除后不能重新加入（停用且未选中时复选框禁用）。
const tagOptions = computed<TagOption[]>(() => {
  const category = draftCategory.value
  if (category === null) return []
  const confirmed = new Set(base.value.confirmed)
  const known = new Set(props.tags.map((tag) => tag.key))
  const options: TagOption[] = props.tags
    .filter((tag) => tag.category_key === category && (tag.active || confirmed.has(tag.key)))
    .map((tag) => ({ key: tag.key, name: tag.name, active: tag.active, missing: false }))
  if (category === base.value.category) {
    for (const key of base.value.confirmed) {
      if (!known.has(key)) options.push({ key, name: '标签名称暂不可用', active: false, missing: true })
    }
  }
  return options
})

function isSelected(key: string): boolean {
  return selected.value.includes(key)
}

// 切换用途时去掉不属于新用途的标签；“待判断”（null）清空全部标签。
function setCategory(key: string | null) {
  if (draftCategory.value === key) return
  draftCategory.value = key
  if (key === null) {
    selected.value = []
    return
  }
  const allowed = new Set(
    props.tags.filter((tag) => tag.category_key === key).map((tag) => tag.key),
  )
  selected.value = selected.value.filter((tagKey) => allowed.has(tagKey))
}

function toggle(option: TagOption, value: boolean | 'indeterminate') {
  const checked = value === true
  if (checked && !option.active && !isSelected(option.key)) return
  selected.value = checked
    ? Array.from(new Set([...selected.value, option.key]))
    : selected.value.filter((entry) => entry !== option.key)
}

const verdictIcons = {
  match: CircleCheck,
  no_match: CircleMinus,
  insufficient: CircleHelp,
} as const

const verdictText: Record<TagVerdict, string> = {
  match: '匹配',
  no_match: '不匹配',
  insufficient: '证据不足',
}

function suggestionBadge(key: string) {
  const suggestion = latest.value.get(key)
  if (!suggestion) {
    return { text: '无 Agent 建议', tone: 'neutral' as const, icon: CircleSlash }
  }
  return {
    text: `Agent 建议：${verdictText[suggestion.verdict]} · 置信度 ${formatConfidence(suggestion.confidence)}`,
    tone: suggestion.verdict === 'match' ? ('success' as const) : ('neutral' as const),
    icon: verdictIcons[suggestion.verdict],
  }
}

// 管理员选择与建议不一致时用文字说明：覆盖相反建议、手动添加、未采纳匹配建议。
function decisionNote(key: string): string | null {
  const suggestion = latest.value.get(key)
  if (isSelected(key)) {
    if (!suggestion) return '手动添加：没有 Agent 建议'
    if (suggestion.verdict === 'match') return '已采纳 Agent 建议'
    return `已覆盖 Agent 建议（${verdictText[suggestion.verdict]}）`
  }
  if (suggestion?.verdict === 'match') return '未采纳 Agent 匹配建议'
  return null
}

function sameSet(a: readonly string[], b: readonly string[]): boolean {
  if (a.length !== b.length) return false
  const set = new Set(b)
  return a.every((entry) => set.has(entry))
}

const dirty = computed(
  () =>
    draftCategory.value !== base.value.category || !sameSet(selected.value, base.value.confirmed),
)

const baseVersionUsable = computed(() => isUsableVersion(base.value.version))
const latestVersion = computed(() => props.group.version ?? null)
const stale = computed(() => latestVersion.value !== base.value.version)

watch(
  () => props.error,
  (error) => {
    if (error instanceof CatalogApiError && error.kind === 'conflict') {
      conflict.value = error
      reloaded.value = false
    }
  },
  { immediate: true },
)

// 显式重新读取之后详情被替换：只记录“已读取”，不改草稿。
watch(
  () => props.group,
  () => {
    if (!awaitingReload.value) return
    awaitingReload.value = false
    reloaded.value = true
  },
)

watch(
  () => props.refreshError,
  (error) => {
    if (error) awaitingReload.value = false
  },
)

const otherError = computed(() => {
  if (!props.error) return null
  if (props.error instanceof CatalogApiError && props.error.kind === 'conflict') return null
  return describeCatalogError(props.error)
})

const refreshFailure = computed(() =>
  props.refreshError ? describeCatalogError(props.refreshError) : null,
)

const conflictCopy = computed(() => (conflict.value ? describeCatalogError(conflict.value) : null))

function versionText(version: number | null | undefined): string {
  return isUsableVersion(version) ? `v${version}` : '无版本'
}

// 保存被阻止的原因：同时用文字写出来，不靠按钮变灰让人猜。
const blocker = computed<string | null>(() => {
  if (props.saving) return null
  if (props.refreshing) return '正在重新读取最新版本，读取完成前不能保存。'
  if (!baseVersionUsable.value) {
    return '这个分组没有可用的版本号，无法安全保存；请先重新读取最新版本。'
  }
  if (conflict.value) {
    return '上次保存因版本冲突被拒绝；请先重新读取最新版本，再以最新版本重新编辑。'
  }
  if (stale.value) {
    return `服务器上的版本（${versionText(latestVersion.value)}）与草稿基于的版本（${versionText(base.value.version)}）不同；请以最新版本重新编辑后再保存。`
  }
  if (!dirty.value) return '没有改动，无需保存。'
  return null
})

const saveDisabled = computed(() => Boolean(props.saving) || blocker.value !== null)

const showReload = computed(
  () => conflict.value !== null || !baseVersionUsable.value || stale.value || refreshFailure.value !== null,
)

const canRebase = computed(
  () => !props.refreshing && !props.saving && (stale.value || reloaded.value),
)

function reload() {
  if (props.refreshing || props.saving) return
  awaitingReload.value = true
  emit('reload')
}

// 显式换基线：旧草稿作为参考保留，新草稿从最新的服务端值开始。
function rebase() {
  if (!canRebase.value) return
  if (dirty.value) {
    referenceDraft.value = {
      category: draftCategory.value,
      tagKeys: [...selected.value],
      version: base.value.version,
    }
  }
  base.value = takeSnapshot(props.group)
  draftCategory.value = base.value.category
  selected.value = [...base.value.confirmed]
  conflict.value = null
  awaitingReload.value = false
  reloaded.value = false
}

function save() {
  if (saveDisabled.value) return
  const expectedVersion = base.value.version
  if (!isUsableVersion(expectedVersion)) return
  const category = draftCategory.value
  emit('save', {
    categoryKey: category,
    tagKeys: category === null ? [] : [...selected.value],
    expectedVersion,
  })
}

const radioFocus =
  'has-[:focus-visible]:outline-2 has-[:focus-visible]:outline-offset-2 has-[:focus-visible]:outline-ring'
</script>

<template>
  <form
    class="mt-3 space-y-3 rounded-md border bg-background p-3"
    aria-label="分组分类编辑"
    @submit.prevent="save"
  >
    <p class="text-xs text-muted-foreground" data-testid="draft-version">
      草稿基于分组版本：<strong class="text-foreground">{{ versionText(base.version) }}</strong>
      （打开编辑器时的快照；刷新详情不会改动草稿）
    </p>

    <Alert v-if="conflictCopy" variant="destructive" data-testid="conflict-alert">
      <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
      <div class="grid gap-1">
        <AlertTitle>版本冲突：这个分组的分类已被更新</AlertTitle>
        <AlertDescription>
          {{ conflictCopy.detail }}
          草稿没有保存，也不会自动重试或覆盖；你的选择仍保留在下方供参考。
        </AlertDescription>
      </div>
    </Alert>

    <Alert v-else-if="otherError" variant="destructive" data-testid="save-error">
      <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
      <div class="grid gap-1">
        <AlertTitle>{{ otherError.title }}</AlertTitle>
        <AlertDescription>{{ otherError.detail }}</AlertDescription>
      </div>
    </Alert>

    <Alert v-if="!conflictCopy && !baseVersionUsable" variant="warning" data-testid="missing-version">
      <TriangleAlert class="mt-0.5 size-5 shrink-0 text-warning" aria-hidden="true" />
      <AlertDescription>
        后端没有给出这个分组的版本号，无法判断是否会覆盖别人的修改，所以不能保存。
      </AlertDescription>
    </Alert>

    <Alert
      v-else-if="!conflictCopy && stale"
      variant="warning"
      data-testid="stale-version"
    >
      <TriangleAlert class="mt-0.5 size-5 shrink-0 text-warning" aria-hidden="true" />
      <AlertDescription>
        服务器上已有更新版本（{{ versionText(latestVersion) }}），当前草稿仍基于
        {{ versionText(base.version) }}，不会被自动替换。
      </AlertDescription>
    </Alert>

    <Alert v-if="refreshFailure" variant="destructive" data-testid="refresh-error">
      <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
      <div class="grid gap-1">
        <AlertTitle>重新读取失败：{{ refreshFailure.title }}</AlertTitle>
        <AlertDescription>{{ refreshFailure.detail }}</AlertDescription>
      </div>
    </Alert>

    <div v-if="showReload || canRebase" class="flex flex-wrap items-center gap-2">
      <Button
        v-if="showReload"
        type="button"
        variant="outline"
        size="sm"
        :disabled="refreshing || saving"
        @click="reload"
      >
        <LoaderCircle
          v-if="refreshing"
          class="size-4 animate-spin motion-reduce:animate-none"
          aria-hidden="true"
        />
        <RefreshCw v-else aria-hidden="true" />
        {{ refreshing ? '正在重新读取' : '重新读取最新版本' }}
      </Button>
      <Button v-if="canRebase" type="button" size="sm" @click="rebase">
        以最新版本重新编辑
      </Button>
      <span v-if="reloaded && !stale" class="text-xs text-muted-foreground">
        已重新读取，版本没有变化（{{ versionText(latestVersion) }}）。
      </span>
    </div>

    <section
      v-if="referenceDraft"
      class="rounded-md border border-dashed bg-card p-2 text-sm"
      aria-label="参考草稿"
      data-testid="reference-draft"
    >
      <p class="text-xs font-medium text-muted-foreground">
        参考草稿（基于 {{ versionText(referenceDraft.version) }}，只读，不会被提交）
      </p>
      <p class="mt-1">
        用途：<code v-if="referenceDraft.category" class="text-xs">{{ ruleLabel(referenceDraft.category) }}</code>
        <span v-else>待判断</span>
      </p>
      <p class="mt-0.5">
        标签：
        <template v-if="referenceDraft.tagKeys.length">
          {{ referenceDraft.tagKeys.map((key) => tagLabel(key)).join('、') }}
        </template>
        <template v-else>无</template>
      </p>
    </section>

    <fieldset>
      <legend class="text-sm font-medium text-foreground">适用范围</legend>
      <p class="mt-0.5 text-xs text-muted-foreground">
        一个分组只属于一个分类；“待判断”表示暂不归类，会清空标签。确认值不会被后续建议覆盖。
      </p>
      <div class="mt-2 flex flex-wrap gap-2">
        <label
          :class="[
            'inline-flex min-h-9 cursor-pointer items-center gap-2 rounded-md border border-border bg-card px-3 py-1 text-sm has-[:checked]:border-primary has-[:checked]:bg-accent has-[:checked]:text-accent-foreground',
            radioFocus,
          ]"
        >
          <input
            type="radio"
            name="group-category"
            class="sr-only"
            value=""
            :checked="draftCategory === null"
            @change="setCategory(null)"
          />
          <Hand class="size-4" aria-hidden="true" />
          <span>待判断</span>
        </label>
        <label
          v-for="key in categoryOptions"
          :key="key"
          :class="[
            'inline-flex min-h-9 cursor-pointer items-center gap-2 rounded-md border border-border bg-card px-3 py-1 text-sm has-[:checked]:border-primary has-[:checked]:bg-accent has-[:checked]:text-accent-foreground',
            radioFocus,
          ]"
        >
          <input
            type="radio"
            name="group-category"
            class="sr-only"
            :value="key"
            :checked="draftCategory === key"
            @change="setCategory(key)"
          />
          <span class="text-xs">{{ ruleLabel(key) }}</span>
        </label>
      </div>
      <p v-if="!categoryOptions.length" class="mt-2 text-sm text-muted-foreground">
        还没有可用的适用范围。先在「标签规则」里添加范围和标签，再回到这里确认分类。
      </p>
      <p class="mt-2 text-xs text-muted-foreground" data-testid="category-state">
        当前选择：
        <template v-if="draftCategory"><code>{{ ruleLabel(draftCategory) }}</code></template>
        <template v-else>待判断（保存时提交 null，并清空标签）</template>
      </p>
    </fieldset>

    <fieldset>
      <legend class="text-sm font-medium text-foreground">标签</legend>
      <p class="mt-0.5 text-xs text-muted-foreground">
        可选当前用途下所有启用的标签。Agent 建议只作参考：不匹配与证据不足同样列出，
        不会自动勾选，管理员可以主动覆盖。
      </p>
      <p v-if="draftCategory === null" class="mt-2 text-sm text-muted-foreground">
        “待判断”下没有标签；先选择一个适用范围。
      </p>
      <div v-else-if="tagOptions.length" class="mt-2 grid gap-2 sm:grid-cols-2">
        <label
          v-for="option in tagOptions"
          :key="option.key"
          class="flex items-start gap-2 rounded-md border border-border bg-card p-2"
          :class="!option.active && 'opacity-80'"
          :data-tag-key="option.key"
        >
          <Checkbox
            class="focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
            :aria-label="option.name"
            :model-value="isSelected(option.key)"
            :disabled="!option.active && !isSelected(option.key)"
            @update:model-value="(value) => toggle(option, value)"
          />
          <span class="min-w-0 space-y-1">
            <span class="block text-sm text-foreground">{{ option.name }}</span>
            <span class="flex flex-wrap gap-1">
              <StatusBadge
                :tone="suggestionBadge(option.key).tone"
                :icon="suggestionBadge(option.key).icon"
              >
                {{ suggestionBadge(option.key).text }}
              </StatusBadge>
              <StatusBadge v-if="!option.active" tone="warning">
                {{ option.missing ? '标签定义缺失' : '已停用' }}
              </StatusBadge>
            </span>
            <span v-if="decisionNote(option.key)" class="block text-xs text-foreground">
              {{ decisionNote(option.key) }}
            </span>
            <span
              v-if="!option.active && isSelected(option.key)"
              class="block text-xs text-muted-foreground"
            >
              已确认的停用标签：可保持，也可移除；移除后不能重新加入。
            </span>
            <span
              v-else-if="!option.active"
              class="block text-xs text-muted-foreground"
            >
              停用标签不能重新加入。
            </span>
          </span>
        </label>
      </div>
      <p v-else class="mt-2 text-sm text-muted-foreground">
        这个用途下还没有启用的标签。
      </p>
    </fieldset>

    <p class="text-xs text-muted-foreground">
      只修改本系统的分类与标签，不改原站分组名、描述、调度或路由，也不改 Agent 建议内容。
    </p>

    <p v-if="blocker" id="classification-save-blocker" class="text-xs text-foreground" data-testid="save-blocker">
      {{ blocker }}
    </p>

    <div class="flex flex-wrap gap-2">
      <Button
        type="submit"
        size="sm"
        :disabled="saveDisabled"
        :aria-describedby="blocker ? 'classification-save-blocker' : undefined"
      >
        <LoaderCircle
          v-if="saving"
          class="size-4 animate-spin motion-reduce:animate-none"
          aria-hidden="true"
        />
        <Save v-else aria-hidden="true" />
        {{ saving ? '保存中' : '保存分类' }}
      </Button>
      <Button type="button" variant="ghost" size="sm" :disabled="saving" @click="emit('cancel')">
        取消
      </Button>
    </div>
  </form>
</template>
