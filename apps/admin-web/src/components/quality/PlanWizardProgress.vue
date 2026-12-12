<script setup lang="ts">
import { computed } from 'vue'

// 分步向导的步骤轨：数字顺序是真实顺序，不是装饰。
// 已到达的步骤可以按键盘回到；当前步骤用 aria-current="step" 标出。
// 窄屏只留数字与当前步骤说明，避免横向滚动。

interface PlanWizardStep {
  id: string
  label: string
}

const props = defineProps<{
  steps: readonly PlanWizardStep[]
  current: string
  visited: readonly string[]
  /** 当前停在进阶设置时的名称；null 表示停留在主步骤。 */
  advanced: string | null
}>()

const emit = defineEmits<{ select: [id: string] }>()

const currentIndex = computed(() =>
  Math.max(
    0,
    props.steps.findIndex((step) => step.id === props.current),
  ),
)
const currentLabel = computed(() => props.steps[currentIndex.value]?.label ?? '')

function reached(id: string): boolean {
  return props.visited.includes(id)
}

function isCurrent(id: string): boolean {
  return id === props.current && props.advanced === null
}
</script>

<template>
  <nav aria-label="方案编辑步骤" class="shrink-0 border-b px-3 py-2 sm:px-4 sm:py-3">
    <ol class="flex flex-wrap items-center gap-x-0.5 gap-y-1">
      <li v-for="(step, index) in steps" :key="step.id">
        <button
          type="button"
          class="inline-flex min-h-11 items-center gap-1.5 rounded-md px-1.5 text-xs font-medium transition-colors sm:min-h-9"
          :class="
            isCurrent(step.id)
              ? 'text-foreground'
              : reached(step.id)
                ? 'text-muted-foreground hover:bg-accent hover:text-accent-foreground'
                : 'text-muted-foreground/60'
          "
          :aria-current="isCurrent(step.id) ? 'step' : undefined"
          :disabled="!reached(step.id) || isCurrent(step.id)"
          @click="emit('select', step.id)"
        >
          <span
            class="grid size-6 shrink-0 place-items-center rounded-full border text-[11px] font-semibold tabular-nums"
            :class="
              isCurrent(step.id)
                ? 'border-primary bg-primary text-primary-foreground'
                : reached(step.id)
                  ? 'border-primary/50 bg-card text-primary'
                  : 'border-border bg-card'
            "
            aria-hidden="true"
          >
            {{ index + 1 }}
          </span>
          <span class="hidden sm:inline">{{ step.label }}</span>
          <span class="sr-only sm:hidden">{{ step.label }}</span>
        </button>
      </li>
    </ol>
    <p class="mt-1 text-xs text-muted-foreground sm:hidden">
      第 {{ currentIndex + 1 }} / {{ steps.length }} 步：{{ currentLabel }}
      <template v-if="advanced"> · 进阶：{{ advanced }}</template>
    </p>
    <p v-if="advanced" class="mt-1 hidden text-xs text-muted-foreground sm:block">
      进阶设置：{{ advanced }} · 完成后回到复核
    </p>
  </nav>
</template>
