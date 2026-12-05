<script setup lang="ts">
import { computed, ref } from 'vue'
import { ChevronDown, Eye, LoaderCircle, Pencil, Play, TriangleAlert } from '@lucide/vue'
import type { IntakeRule } from '@/api/intake'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import type { ListState } from '@/composables/useIntake'
import { describeIntakeError, isIntakeRetryable } from '@/lib/intake-error'
import {
  checkCopy,
  formatMaxMultiplier,
  matchModeCopy,
  ruleStatusCopy,
  targetGroupName,
} from '@/lib/intake-format'
import type { RulePurposeGroup } from '@/lib/intake-format'

// 规则按「用途 → 下游实例 → 目标分组」浏览，每一层都可单独折叠。
// 折叠和用途筛选只影响显示：组内成员、匹配方式和执行范围都来自服务端。
const props = defineProps<{
  state: ListState<IntakeRule>
  groups: RulePurposeGroup[]
  purposeKey: string | null
  busy?: boolean
}>()

const emit = defineEmits<{
  purpose: [key: string | null]
  preview: [id: string]
  edit: [rule: IntakeRule]
  toggle: [rule: IntakeRule]
  enqueue: [rule: IntakeRule]
  retry: []
}>()

const collapsed = ref<Set<string>>(new Set())

const purposeOptions = computed(() =>
  props.groups.map((group) => ({ key: group.purposeKey, name: group.purposeName })),
)

/** 用途下的规则数只统计当前已读取的规则，不推断未读取范围。 */
function ruleCount(purpose: RulePurposeGroup): number {
  return purpose.instances.reduce(
    (sum, instance) => sum + instance.groups.reduce((count, target) => count + target.rules.length, 0),
    0,
  )
}

const totalRules = computed(() =>
  props.groups.reduce((sum, purpose) => sum + ruleCount(purpose), 0),
)

/** 每个用途的规则数；筛选只改变显示，计数始终来自当前已读取的规则。 */
const countByPurpose = computed(
  () => new Map(props.groups.map((group) => [group.purposeKey, ruleCount(group)])),
)

function enabledCount(rules: readonly IntakeRule[]): number {
  return rules.filter((rule) => rule.enabled).length
}

const visible = computed(() =>
  props.purposeKey === null
    ? props.groups
    : props.groups.filter((group) => group.purposeKey === props.purposeKey),
)

const hiddenByFilter = computed(
  () => props.purposeKey !== null && visible.value.length === 0 && props.groups.length > 0,
)

function isCollapsed(key: string): boolean {
  return collapsed.value.has(key)
}

function collapseKey(purposeKey: string, instanceId: string, groupId: string | null): string {
  // 用途、实例和分组都进入键：不同层级的同名分组各自折叠，互不影响。
  return `${purposeKey}\u001f${instanceId}\u001f${groupId ?? ''}`
}

function toggleCollapse(key: string) {
  const next = new Set(collapsed.value)
  if (next.has(key)) next.delete(key)
  else next.add(key)
  collapsed.value = next
}

function errorCopy() {
  return describeIntakeError(props.state.error)
}

const chipClass =
  'inline-flex min-h-8 items-center gap-1.5 rounded-full border border-border bg-card px-2.5 py-0.5 text-xs font-medium text-foreground transition-colors hover:bg-accent hover:text-accent-foreground aria-pressed:border-primary aria-pressed:bg-accent aria-pressed:text-accent-foreground disabled:pointer-events-none disabled:opacity-60'
</script>

<template>
  <div :aria-busy="state.phase === 'loading'" class="space-y-3">
    <p v-if="state.phase === 'idle'" class="rounded-lg border bg-card p-4 text-sm">
      尚未读取：这里显示同源后端返回的入库规则。
    </p>

    <div
      v-else-if="state.phase === 'loading'"
      role="status"
      class="flex items-center gap-2 rounded-lg border bg-card p-4 text-sm text-muted-foreground"
    >
      <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
      正在载入规则…
    </div>

    <Alert v-else-if="state.phase === 'error'" variant="destructive">
      <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
      <div class="grid gap-1">
        <AlertTitle>{{ errorCopy().title }}</AlertTitle>
        <AlertDescription>{{ errorCopy().detail }}</AlertDescription>
        <div v-if="isIntakeRetryable(state.error)" class="mt-2">
          <Button variant="outline" size="sm" @click="emit('retry')">重试</Button>
        </div>
      </div>
    </Alert>

    <div
      v-else-if="groups.length === 0"
      class="rounded-lg border border-dashed bg-card p-8 text-center"
    >
      <p class="font-medium">还没有入库规则</p>
      <p class="mx-auto mt-1 max-w-prose text-sm text-muted-foreground">
        新建规则后先预览命中；规则默认关闭，保存和预览都不会隐式启用。
      </p>
    </div>

    <template v-else>
      <div class="flex flex-wrap items-center gap-x-2 gap-y-1.5" role="group" aria-label="按用途浏览规则">
        <span class="text-xs font-medium text-muted-foreground">用途分类</span>
        <button
          type="button"
          :class="chipClass"
          :aria-pressed="purposeKey === null"
          @click="emit('purpose', null)"
        >
          全部
          <span class="text-[11px] tabular-nums opacity-70">{{ totalRules }}</span>
        </button>
        <button
          v-for="item in purposeOptions"
          :key="item.key"
          type="button"
          :class="chipClass"
          :aria-pressed="purposeKey === item.key"
          @click="emit('purpose', purposeKey === item.key ? null : item.key)"
        >
          {{ item.name }}
          <span class="text-[11px] tabular-nums opacity-70">{{ countByPurpose.get(item.key) ?? 0 }}</span>
        </button>
        <details class="ml-auto text-[11px] text-muted-foreground">
          <summary class="cursor-pointer hover:text-foreground">浏览范围说明</summary>
          <p class="mt-1 max-w-prose leading-5">
            用途取自规则标签在目录里的类别；筛选、分类与折叠只影响显示，不改变匹配、目标或执行范围。
          </p>
        </details>
      </div>

      <p
        v-if="hiddenByFilter"
        class="rounded-lg border border-dashed bg-card p-6 text-center text-sm text-muted-foreground"
      >
        所选用途下没有规则。选择「全部」可查看全部规则。
      </p>

      <section
        v-for="purpose in visible"
        :key="purpose.purposeKey"
        :aria-label="`用途 ${purpose.purposeName}`"
        class="space-y-2"
      >
        <div class="flex flex-wrap items-baseline justify-between gap-x-2 px-0.5">
          <h3 class="flex flex-wrap items-baseline gap-x-2 gap-y-0.5 text-[13px] font-semibold text-foreground">
            {{ purpose.purposeName }}
            <span class="text-[11px] font-normal text-muted-foreground">
              {{ ruleCount(purpose) }} 条规则 · {{ purpose.instances.length }} 个下游实例
            </span>
          </h3>
          <span class="text-[11px] text-muted-foreground">同一用途可指向多个目标分组</span>
        </div>

        <div
          v-for="instance in purpose.instances"
          :key="instance.instanceId"
          role="group"
          :aria-label="`目标实例 ${instance.instanceName}`"
          class="overflow-hidden rounded-lg border bg-card"
        >
          <div class="flex flex-wrap items-baseline justify-between gap-x-2 gap-y-0.5 border-b bg-muted/40 px-3 py-1.5">
            <p class="min-w-0 truncate text-xs font-medium text-foreground">目标实例 {{ instance.instanceName }}</p>
            <span class="shrink-0 text-[11px] font-normal text-muted-foreground">
              {{ instance.groups.length }} 个目标分组
            </span>
          </div>

          <div
            v-for="target in instance.groups"
            :key="target.groupId === null ? '~unspecified' : target.groupId"
            class="border-t border-border first:border-t-0"
          >
            <button
              type="button"
              class="flex w-full flex-wrap items-center justify-between gap-x-2 gap-y-0.5 bg-muted/20 px-3 py-1.5 text-left text-xs font-medium hover:bg-accent/60"
              :aria-expanded="!isCollapsed(collapseKey(purpose.purposeKey, instance.instanceId, target.groupId))"
              @click="toggleCollapse(collapseKey(purpose.purposeKey, instance.instanceId, target.groupId))"
            >
              <span class="flex min-w-0 flex-1 items-center gap-1.5">
                <ChevronDown
                  class="size-3.5 shrink-0 text-muted-foreground transition-transform motion-reduce:transition-none"
                  :class="isCollapsed(collapseKey(purpose.purposeKey, instance.instanceId, target.groupId)) ? '-rotate-90' : ''"
                  aria-hidden="true"
                />
                <span class="truncate text-foreground">{{ target.groupName }}</span>
                <span class="shrink-0 text-[11px] font-normal text-muted-foreground">
                  {{ target.rules.length }} 条规则
                </span>
              </span>
              <span class="shrink-0 text-[11px] font-normal tabular-nums text-muted-foreground">
                {{ enabledCount(target.rules) }} / {{ target.rules.length }} 条已启用
              </span>
            </button>

            <div
              v-show="!isCollapsed(collapseKey(purpose.purposeKey, instance.instanceId, target.groupId))"
              class="overflow-x-auto"
            >
              <table class="w-full min-w-[58rem] border-collapse text-sm">
                <caption class="sr-only">
                  规则列表：倍率上限为精确十进制；停用规则不会入队。
                </caption>
                <thead>
                  <tr class="border-b text-left text-[11px] text-muted-foreground">
                    <th scope="col" class="px-2.5 py-1.5 font-medium">规则</th>
                    <th scope="col" class="px-2.5 py-1.5 font-medium">目标分组</th>
                    <th scope="col" class="px-2.5 py-1.5 font-medium">标签</th>
                    <th scope="col" class="px-2.5 py-1.5 font-medium">倍率上限</th>
                    <th scope="col" class="px-2.5 py-1.5 font-medium">测试方案</th>
                    <th scope="col" class="px-2.5 py-1.5 font-medium">状态</th>
                    <th scope="col" class="sticky right-0 bg-card px-2.5 py-1.5 text-right font-medium">操作</th>
                  </tr>
                </thead>
                <tbody>
                  <tr v-for="rule in target.rules" :key="rule.id" class="border-b align-top last:border-b-0">
                    <td class="px-2.5 py-1.5">
                      <p class="text-xs font-medium text-foreground">{{ rule.name }}</p>
                      <p class="text-[11px] text-muted-foreground">
                        v{{ rule.version }}
                        <span v-if="rule.allow_suggested_tags"> · 允许建议标签试测</span>
                      </p>
                    </td>
                    <td class="px-2.5 py-1.5 text-[11px]">
                      <span v-if="rule.target.group_id">{{ targetGroupName(rule.target) }}</span>
                      <span v-else class="text-muted-foreground">实例内全部目标分组</span>
                    </td>
                    <td class="px-2.5 py-1.5">
                      <div class="flex max-w-64 flex-wrap gap-1">
                        <code
                          v-for="key in rule.tag_keys"
                          :key="key"
                          class="rounded border border-border bg-muted px-1.5 py-0.5 text-[11px]"
                        >
                          {{ key }}
                        </code>
                      </div>
                      <p class="mt-0.5 text-[11px] text-muted-foreground">{{ matchModeCopy(rule.match_mode) }}</p>
                    </td>
                    <td class="px-2.5 py-1.5 text-[11px] tabular-nums">
                      {{ formatMaxMultiplier(rule.max_multiplier) }}
                    </td>
                    <td class="px-2.5 py-1.5 text-[11px]">
                      {{ rule.plan.key }}
                      <span class="block text-muted-foreground">
                        v{{ rule.plan.version }} · {{ rule.plan.rounds }} 轮 ·
                        {{ rule.plan.checks.map(checkCopy).join('、') }}
                      </span>
                    </td>
                    <td class="px-2.5 py-1.5">
                      <Badge :variant="ruleStatusCopy(rule).tone">{{ ruleStatusCopy(rule).text }}</Badge>
                    </td>
                    <td class="sticky right-0 bg-card px-2.5 py-1.5">
                      <div class="flex flex-wrap justify-end gap-1">
                        <Button
                          variant="ghost"
                          size="sm"
                          class="whitespace-nowrap"
                          :disabled="busy"
                          @click="emit('preview', rule.id)"
                        >
                          <Eye aria-hidden="true" />
                          预览
                        </Button>
                        <Button
                          variant="ghost"
                          size="sm"
                          class="whitespace-nowrap"
                          :disabled="busy"
                          @click="emit('edit', rule)"
                        >
                          <Pencil aria-hidden="true" />
                          编辑
                        </Button>
                        <Button
                          variant="ghost"
                          size="sm"
                          class="whitespace-nowrap"
                          :disabled="busy"
                          @click="emit('toggle', rule)"
                        >
                          {{ rule.enabled ? '停用' : '启用' }}
                        </Button>
                        <Button
                          variant="outline"
                          size="sm"
                          class="whitespace-nowrap"
                          :disabled="busy || !rule.enabled"
                          :title="rule.enabled ? '按当前规则版本为可入队模型创建任务' : '规则已停用，启用后才能入队'"
                          @click="emit('enqueue', rule)"
                        >
                          <Play aria-hidden="true" />
                          入队
                        </Button>
                      </div>
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>
          </div>
        </div>
      </section>
    </template>
  </div>
</template>
