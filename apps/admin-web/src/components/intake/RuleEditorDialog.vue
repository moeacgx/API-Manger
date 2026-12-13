<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { usePersonal } from '@/composables/usePersonal'
import { Info, LoaderCircle, TriangleAlert } from '@lucide/vue'
import type { CreateRuleInput, IntakeRule, MatchMode, TestCheck, TestPlan } from '@/api/intake'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { checkCopy, matchModeCopy } from '@/lib/intake-format'

// 规则表单：只编辑规则本身，不在这里入队。
// 新建必须停用（后端对 enabled=true 返回 422）；保存和预览都不会隐式启用。
const props = defineProps<{
  open: boolean
  rule?: IntakeRule | null
  /** 标签选项来自目录的稳定标签；这里只取启用项。 */
  tagOptions: { key: string; name: string }[]
  submitting?: boolean
  errorText?: string | null
}>()

const emit = defineEmits<{
  'update:open': [open: boolean]
  submit: [{ input: CreateRuleInput; expectedVersion: number | null; enabled: boolean }]
}>()

const DEFAULT_PLAN: TestPlan = {
  key: 'm1_simulation',
  version: 1,
  executor: 'deterministic_simulation',
  rounds: 3,
  checks: ['availability', 'text_authenticity'],
}

const CHECKS: TestCheck[] = ['availability', 'text_authenticity', 'image']

const name = ref('')
const personal = usePersonal()
const instanceId = ref('')
const groupId = ref('')
const tagKeys = ref<string[]>([])
const matchMode = ref<MatchMode>('any')
const allowSuggested = ref(false)
const maxMultiplier = ref('')
const minMultiplier = ref('')
const planKey = ref(DEFAULT_PLAN.key)
const planVersion = ref(String(DEFAULT_PLAN.version))
const rounds = ref(String(DEFAULT_PLAN.rounds))
const checks = ref<TestCheck[]>([...DEFAULT_PLAN.checks])
const enabled = ref(false)
const fieldErrors = ref<Record<string, string>>({})

const editing = computed(() => Boolean(props.rule))
const title = computed(() => (editing.value ? '编辑规则' : '新建规则'))

watch(
  () => [props.open, props.rule] as const,
  ([open, rule]) => {
    if (!open) return
    name.value = rule?.name ?? ''
    instanceId.value = rule?.target.instance_id ?? personal.value?.stable_key ?? ''
    groupId.value = rule?.target.group_id ?? ''
    tagKeys.value = rule ? [...rule.tag_keys] : []
    matchMode.value = rule?.match_mode ?? 'any'
    allowSuggested.value = rule?.allow_suggested_tags ?? false
    maxMultiplier.value = rule?.max_multiplier ?? ''
    minMultiplier.value = rule?.min_multiplier ?? ''
    planKey.value = rule?.plan.key ?? DEFAULT_PLAN.key
    planVersion.value = String(rule?.plan.version ?? DEFAULT_PLAN.version)
    rounds.value = String(rule?.plan.rounds ?? DEFAULT_PLAN.rounds)
    checks.value = rule ? [...rule.plan.checks] : [...DEFAULT_PLAN.checks]
    enabled.value = rule?.enabled ?? false
    fieldErrors.value = {}
  },
  { immediate: true },
)

function toggleTag(key: string) {
  tagKeys.value = tagKeys.value.includes(key)
    ? tagKeys.value.filter((item) => item !== key)
    : [...tagKeys.value, key]
}

function toggleCheck(check: TestCheck) {
  checks.value = checks.value.includes(check)
    ? checks.value.filter((item) => item !== check)
    : [...checks.value, check]
}

const DECIMAL = /^\d{1,12}(?:\.\d{1,12})?$/
function comparable(text: string) {
  const [whole = '', fraction = ''] = text.split('.')
  return whole.padStart(12, '0') + fraction.padEnd(12, '0')
}

function validate(): CreateRuleInput | null {
  const errors: Record<string, string> = {}
  if (!name.value.trim()) errors.name = '填写规则名称。'
  if (!instanceId.value.trim()) errors.instance = '填写目标实例 ID。'
  if (!groupId.value.trim()) errors.group = '填写唯一的下游目标分组 ID。'
  if (tagKeys.value.length === 0) errors.tags = '至少选择一个标签；任一/全部按这里选择的标签匹配。'
  if (tagKeys.value.length > 32) errors.tags = '最多 32 个不重复的标签键。'

  const max = maxMultiplier.value.trim()
  const min = minMultiplier.value.trim()
  if (min && !DECIMAL.test(min)) errors.min = '下限须为非负十进制数，整数和小数部分各最多 12 位。'
  if (max && (!DECIMAL.test(max) || !/[1-9]/.test(max))) {
    errors.max = '上限须为正十进制数，整数和小数部分各最多 12 位。'
  } else if (min && max && !errors.min && comparable(min) > comparable(max)) {
    errors.max = '上限不能低于下限。'
  }

  if (!planKey.value.trim()) errors.plan = '填写测试方案键。'
  const version = Number(planVersion.value)
  if (!Number.isInteger(version) || version < 1) errors.planVersion = '方案版本必须是大于零的整数。'
  const roundCount = Number(rounds.value)
  if (!Number.isInteger(roundCount) || roundCount < 1 || roundCount > 20) {
    errors.rounds = '轮数必须是 1–20 的整数。'
  }
  if (checks.value.length === 0) errors.checks = '至少选择一个测项。'

  fieldErrors.value = errors
  if (Object.keys(errors).length > 0) return null

  return {
    name: name.value.trim(),
    tag_keys: [...tagKeys.value],
    match_mode: matchMode.value,
    allow_suggested_tags: allowSuggested.value,
    min_multiplier: min || null,
    max_multiplier: max || null,
    plan: {
      key: planKey.value.trim(),
      version,
      executor: props.rule?.plan.executor ?? DEFAULT_PLAN.executor,
      rounds: roundCount,
      checks: [...checks.value],
    },
    target: {
      instance_id: instanceId.value.trim(),
      group_id: groupId.value.trim(),
    },
  }
}

function submit() {
  const input = validate()
  if (!input) return
  emit('submit', { input, expectedVersion: props.rule?.version ?? null, enabled: editing.value && enabled.value })
}

const chipClass =
  'inline-flex min-h-9 items-center gap-1.5 rounded-full border border-border bg-card px-3 py-1 text-sm text-foreground transition-colors hover:bg-accent hover:text-accent-foreground aria-pressed:border-primary aria-pressed:bg-accent aria-pressed:text-accent-foreground disabled:pointer-events-none disabled:opacity-60'
</script>

<template>
  <Dialog :open="open" @update:open="emit('update:open', $event)">
    <DialogContent class="w-[min(94vw,46rem)]">
      <form class="grid max-h-[88dvh] gap-5 overflow-y-auto p-5" novalidate @submit.prevent="submit">
        <header class="grid gap-1">
          <DialogTitle>{{ title }}</DialogTitle>
          <DialogDescription>
            规则控制匹配范围；预览只读。入队和执行前会复核收录、授权、上架、倍率、标签与目标冲突。
          </DialogDescription>
        </header>

        <Alert v-if="errorText" variant="destructive">
          <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
          <AlertDescription>{{ errorText }}</AlertDescription>
        </Alert>

        <div class="grid gap-4 sm:grid-cols-2">
          <div class="grid gap-1.5 sm:col-span-2">
            <Label for="rule-name">规则名称</Label>
            <Input
              id="rule-name"
              v-model="name"
              autocomplete="off"
              :aria-invalid="Boolean(fieldErrors.name)"
              :aria-describedby="fieldErrors.name ? 'rule-name-error' : undefined"
            />
            <p v-if="fieldErrors.name" id="rule-name-error" class="text-xs text-danger">
              {{ fieldErrors.name }}
            </p>
          </div>

          <div v-if="!personal" class="grid gap-1.5">
            <Label for="rule-instance">目标实例</Label>
            <Input
              id="rule-instance"
              v-model="instanceId"
              autocomplete="off"
              spellcheck="false"
              placeholder="例如：demo-instance"
              :aria-invalid="Boolean(fieldErrors.instance)"
            />
            <p v-if="fieldErrors.instance" class="text-xs text-danger">{{ fieldErrors.instance }}</p>
          </div>

          <div class="grid gap-1.5">
            <Label for="rule-group">下游目标分组 ID</Label>
            <Input
              id="rule-group"
              v-model="groupId"
              autocomplete="off"
              spellcheck="false"
              :aria-invalid="Boolean(fieldErrors.group)"
              required
            />
            <p v-if="fieldErrors.group" role="alert" class="text-xs text-danger">{{ fieldErrors.group }}</p>
          </div>

          <div class="grid gap-1.5">
            <Label for="rule-min">折算倍率下限（含）</Label>
            <Input id="rule-min" v-model="minMultiplier" inputmode="decimal" placeholder="不限" :aria-invalid="Boolean(fieldErrors.min)" />
            <p v-if="fieldErrors.min" role="alert" class="text-xs text-danger">{{ fieldErrors.min }}</p>
          </div>
          <div class="grid gap-1.5">
            <Label for="rule-max">折算倍率上限（含）</Label>
            <Input
              id="rule-max"
              v-model="maxMultiplier"
              inputmode="decimal"
              autocomplete="off"
              placeholder="不限"
              :aria-invalid="Boolean(fieldErrors.max)"
              aria-describedby="rule-max-help"
            />
            <p id="rule-max-help" class="text-xs text-muted-foreground">
              留空不限，仍须有当前核验的人民币 Token 基准报价。
            </p>
            <p v-if="fieldErrors.max" class="text-xs text-danger">{{ fieldErrors.max }}</p>
          </div>
        </div>

        <fieldset class="grid gap-2">
          <legend class="text-sm font-medium">标签与匹配方式</legend>
          <p class="text-xs text-muted-foreground">默认只匹配管理员已确认的标签；停用或无法解析的键不会匹配。</p>
          <div class="flex flex-wrap gap-2" role="group" aria-label="规则标签">
            <button
              v-for="tag in tagOptions"
              :key="tag.key"
              type="button"
              :class="chipClass"
              :aria-pressed="tagKeys.includes(tag.key)"
              @click="toggleTag(tag.key)"
            >
              {{ tag.name }}
              <code class="text-xs text-muted-foreground">{{ tag.key }}</code>
            </button>
          </div>
          <p v-if="fieldErrors.tags" class="text-xs text-danger">{{ fieldErrors.tags }}</p>

          <div class="flex flex-wrap items-center gap-2" role="group" aria-label="标签匹配方式">
            <button
              v-for="mode in (['any', 'all'] as MatchMode[])"
              :key="mode"
              type="button"
              :class="chipClass"
              :aria-pressed="matchMode === mode"
              @click="matchMode = mode"
            >
              {{ matchModeCopy(mode) }}
            </button>
          </div>
        </fieldset>

        <fieldset class="grid gap-3 rounded-md border p-3">
          <legend class="px-1 text-sm font-medium">测试方案</legend>
          <div class="grid gap-3 sm:grid-cols-3">
            <div class="grid gap-1.5">
              <Label for="rule-plan-key">方案键</Label>
              <Input id="rule-plan-key" v-model="planKey" autocomplete="off" spellcheck="false" />
              <p v-if="fieldErrors.plan" class="text-xs text-danger">{{ fieldErrors.plan }}</p>
            </div>
            <div class="grid gap-1.5">
              <Label for="rule-plan-version">方案版本</Label>
              <Input id="rule-plan-version" v-model="planVersion" inputmode="numeric" autocomplete="off" />
              <p v-if="fieldErrors.planVersion" class="text-xs text-danger">{{ fieldErrors.planVersion }}</p>
            </div>
            <div class="grid gap-1.5">
              <Label for="rule-plan-rounds">轮数（1–20）</Label>
              <Input id="rule-plan-rounds" v-model="rounds" inputmode="numeric" autocomplete="off" />
              <p v-if="fieldErrors.rounds" class="text-xs text-danger">{{ fieldErrors.rounds }}</p>
            </div>
          </div>
          <p class="text-xs text-muted-foreground">方案 key/version 不可变；同版本改内容会被后端拒绝（409），需提升版本。</p>

          <div class="grid gap-1.5">
            <span class="text-sm font-medium">测项</span>
            <div class="flex flex-wrap gap-2" role="group" aria-label="测试测项">
              <button
                v-for="check in CHECKS"
                :key="check"
                type="button"
                :class="chipClass"
                :aria-pressed="checks.includes(check)"
                @click="toggleCheck(check)"
              >
                {{ checkCopy(check) }}
              </button>
            </div>
            <p class="text-xs text-muted-foreground">绘画测项本期明确不适用；任务会保留不适用证据。</p>
            <p v-if="fieldErrors.checks" class="text-xs text-danger">{{ fieldErrors.checks }}</p>
          </div>
        </fieldset>

        <div class="grid gap-3 rounded-md border bg-muted/40 p-3">
          <label class="flex items-start gap-2 text-sm">
            <Checkbox
              :model-value="allowSuggested"
              class="mt-0.5"
              @update:model-value="allowSuggested = $event === true"
            />
            <span>
              允许有证据的 Agent 建议标签先试测
              <span class="block text-xs text-muted-foreground">
                只影响是否允许试测，不授予任何下游同步或自动绑定权限。
              </span>
            </span>
          </label>
          <label class="flex items-start gap-2 text-sm">
            <Checkbox
              :model-value="enabled"
              class="mt-0.5"
              :disabled="!editing"
              @update:model-value="enabled = $event === true"
            />
            <span>
              启用这条规则
              <span class="flex items-center gap-1 text-xs text-muted-foreground">
                <Info class="size-3.5" aria-hidden="true" />
                {{
                  editing
                    ? '启停同样走保存；停用不改写已完成任务或下游线路。'
                    : '新建规则必须停用；创建后可在列表里启用。'
                }}
              </span>
            </span>
          </label>
        </div>

        <footer class="flex flex-wrap justify-end gap-2">
          <DialogClose as-child>
            <Button variant="ghost" type="button">取消</Button>
          </DialogClose>
          <Button type="submit" :disabled="submitting">
            <LoaderCircle v-if="submitting" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
            {{ editing ? '保存规则' : '创建规则' }}
          </Button>
        </footer>
      </form>
    </DialogContent>
  </Dialog>
</template>
