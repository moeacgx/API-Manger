<script setup lang="ts">
import { computed, ref, useId, watch } from 'vue'
import { ChevronDown, ChevronUp, SlidersHorizontal } from '@lucide/vue'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { CHECK_KINDS, checkKindConfigured, checkKindLabel } from '@/lib/quality-format'
import type { CheckDraft, CheckMode } from '@/lib/quality-draft'

// 单个测项：先选未使用/可选/必测，样本数按需展开，不把 7 个测项的输入框全部摊开。
// 默认值来自草稿；展开或收起都不改数值。

const props = defineProps<{
  check: CheckDraft
  samplesError?: string | null
  minimumError?: string | null
}>()

const emit = defineEmits<{
  'update:mode': [mode: CheckMode]
  'update:samples': [value: string]
  'update:minimum': [value: string]
}>()

const MODES: { value: CheckMode; label: string }[] = [
  { value: 'off', label: '未使用' },
  { value: 'optional', label: '可选' },
  { value: 'required', label: '必测' },
]

const uid = useId()
const detailsOpen = ref(false)
const samplesId = `plan-check-${uid}-samples`
const minimumId = `plan-check-${uid}-minimum`

const label = computed(() => checkKindLabel(props.check.kind))
const note = computed(
  () => CHECK_KINDS.find((item) => item.kind === props.check.kind)?.note ?? '',
)
const unconfiguredRequired = computed(
  () => props.check.mode === 'required' && !checkKindConfigured(props.check.kind),
)

// 字段出现错误时自动展开样本输入，错误就在该项内，不要求用户猜。
watch(
  () => props.samplesError ?? props.minimumError,
  (error) => {
    if (error) detailsOpen.value = true
  },
  { immediate: true },
)
</script>

<template>
  <div class="py-3" :data-check-kind="check.kind">
    <div class="flex flex-wrap items-start justify-between gap-x-3 gap-y-2">
      <div class="min-w-0 flex-1">
        <p class="text-sm font-medium">{{ label }}</p>
        <p class="text-xs text-muted-foreground">{{ note }}</p>
        <p v-if="unconfiguredRequired" class="mt-0.5 text-xs text-warning">
          执行器尚未接线；设为必测只会得到未配置，不能算通过。
        </p>
      </div>

      <fieldset class="flex flex-wrap items-center gap-1">
        <legend class="sr-only">{{ label }} 的测项选择</legend>
        <label v-for="option in MODES" :key="option.value" class="cursor-pointer">
          <input
            type="radio"
            class="peer sr-only"
            :name="`plan-check-${uid}`"
            :value="option.value"
            :checked="check.mode === option.value"
            @change="emit('update:mode', option.value)"
          />
          <span
            class="inline-flex min-h-9 items-center rounded-md border px-2.5 text-xs font-medium transition-colors peer-checked:border-primary peer-checked:bg-primary peer-checked:text-primary-foreground peer-focus-visible:outline-2 peer-focus-visible:outline-offset-2 peer-focus-visible:outline-ring"
          >
            {{ option.label }}
          </span>
        </label>
      </fieldset>
    </div>

    <div v-if="check.mode !== 'off'" class="mt-2">
      <button
        type="button"
        class="inline-flex min-h-9 items-center gap-1.5 rounded-md px-1.5 text-xs text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground"
        :aria-expanded="detailsOpen ? 'true' : 'false'"
        :aria-controls="`${samplesId}-details`"
        :data-testid="`check-samples-${check.kind}`"
        @click="detailsOpen = !detailsOpen"
      >
        <SlidersHorizontal class="size-3.5" aria-hidden="true" />
        样本 {{ check.samples.trim() || '—' }} / 最少 {{ check.minimum_samples.trim() || '—' }}
        <component :is="detailsOpen ? ChevronUp : ChevronDown" class="size-3.5" aria-hidden="true" />
      </button>

      <div
        v-if="detailsOpen"
        :id="`${samplesId}-details`"
        class="mt-1 grid gap-2 rounded-md bg-muted/40 p-2 sm:grid-cols-2"
      >
        <div class="grid gap-1">
          <Label :for="samplesId" class="text-xs">每次样本数（1–32）</Label>
          <Input
            :id="samplesId"
            :model-value="check.samples"
            inputmode="numeric"
            autocomplete="off"
            :aria-invalid="samplesError ? 'true' : undefined"
            @update:model-value="emit('update:samples', $event)"
          />
          <p v-if="samplesError" class="text-xs text-danger">{{ samplesError }}</p>
        </div>
        <div class="grid gap-1">
          <Label :for="minimumId" class="text-xs">最少通过样本（1–样本数）</Label>
          <Input
            :id="minimumId"
            :model-value="check.minimum_samples"
            inputmode="numeric"
            autocomplete="off"
            :aria-invalid="minimumError ? 'true' : undefined"
            @update:model-value="emit('update:minimum', $event)"
          />
          <p v-if="minimumError" class="text-xs text-danger">{{ minimumError }}</p>
        </div>
      </div>
    </div>
  </div>
</template>
