<script setup lang="ts">
import { useCatalogRuleLabel } from '@/lib/catalog-rule-labels'
import { computed } from 'vue'
import { CircleCheck, CircleHelp, CircleMinus, type LucideIcon } from '@lucide/vue'
import type { GroupInfo, TagItem, TagVerdict } from '@/api/catalog'
import {
  classificationDiff,
  formatConfidence,
  formatRawValue,
  formatTimestamp,
  groupSuggestionsByVerdict,
  verdictStatus,
} from '@/lib/catalog-format'
import StatusBadge from './StatusBadge.vue'

const ruleLabel = useCatalogRuleLabel()

const props = defineProps<{
  group: GroupInfo
  tags: TagItem[]
}>()

const verdicts: TagVerdict[] = ['match', 'no_match', 'insufficient']

const verdictIcons: Record<TagVerdict, LucideIcon> = {
  match: CircleCheck,
  no_match: CircleMinus,
  insufficient: CircleHelp,
}

const tagNames = computed(() => new Map(props.tags.map((tag) => [tag.key, tag.name])))
const grouped = computed(() => groupSuggestionsByVerdict(props.group.suggested_tag_keys))
const diff = computed(() =>
  classificationDiff(props.group.confirmed_tag_keys, props.group.suggested_tag_keys),
)
const hasSuggestions = computed(() => props.group.suggested_tag_keys.length > 0)

function tagLabel(key: string): string {
  return tagNames.value.get(key) ?? ruleLabel(key, '标签名称暂不可用')
}

function namesFor(keys: readonly string[]): string {
  return keys.map((key) => tagLabel(key)).join('、')
}
</script>

<template>
  <div class="mt-3 space-y-3">
    <div class="grid gap-3 sm:grid-cols-2">
      <div>
        <p class="text-xs font-medium text-muted-foreground">已确认</p>
        <div
          v-if="group.confirmed_tag_keys.length"
          class="mt-1 flex flex-wrap gap-1"
          data-confirmed-tags
        >
          <span
            v-for="key in group.confirmed_tag_keys"
            :key="key"
            class="rounded border border-border bg-muted px-1.5 py-0.5 text-xs"
          >
            {{ tagLabel(key) }}
          </span>
        </div>
        <p v-else class="mt-1 text-xs text-muted-foreground">尚未确认分类或标签</p>
        <p v-if="group.category_key" class="mt-1 text-xs text-muted-foreground">
          分类：<code>{{ ruleLabel(group.category_key) }}</code>
        </p>
      </div>

      <div>
        <p class="text-xs font-medium text-muted-foreground">建议结论</p>
        <p v-if="!hasSuggestions" class="mt-1 text-xs text-muted-foreground">
          暂无建议；没写声明不等于不匹配。
        </p>
        <p v-else class="mt-1 text-xs text-muted-foreground">
          匹配 {{ grouped.match.length }} · 不匹配 {{ grouped.no_match.length }} · 证据不足
          {{ grouped.insufficient.length }}
        </p>
        <p v-if="diff.differs" class="mt-1 text-xs text-warning">
          建议与确认不同：
          <template v-if="diff.suggestedOnly.length">
            建议新增 {{ namesFor(diff.suggestedOnly) }}
          </template>
          <template v-if="diff.suggestedOnly.length && diff.confirmedOnly.length">；</template>
          <template v-if="diff.confirmedOnly.length">
            确认独有 {{ namesFor(diff.confirmedOnly) }}
          </template>
        </p>
        <p v-else-if="hasSuggestions" class="mt-1 text-xs text-muted-foreground">
          最新建议与确认值一致。
        </p>
      </div>
    </div>

    <div v-if="hasSuggestions" class="space-y-3">
      <template v-for="verdict in verdicts" :key="verdict">
        <section v-if="grouped[verdict].length" :aria-label="verdictStatus(verdict).text">
          <div class="flex flex-wrap items-center gap-2">
            <StatusBadge :tone="verdictStatus(verdict).tone" :icon="verdictIcons[verdict]">
              {{ verdictStatus(verdict).text }}
            </StatusBadge>
            <span class="text-xs text-muted-foreground">{{ grouped[verdict].length }} 条</span>
          </div>
          <ul class="mt-1 space-y-2">
            <li
              v-for="(suggestion, index) in grouped[verdict]"
              :key="`${suggestion.key}-${suggestion.created_at}-${index}`"
              class="rounded-md border bg-card p-2"
            >
              <div class="flex flex-wrap items-baseline justify-between gap-2">
                <p class="text-sm font-medium break-words text-foreground">
                  {{ tagLabel(suggestion.key) }}
                </p>
                <p class="text-xs text-muted-foreground">
                  置信度 {{ formatConfidence(suggestion.confidence) }}
                </p>
              </div>
              <p class="mt-1 text-sm break-words text-foreground">
                理由：{{ formatRawValue(suggestion.reason) }}
              </p>
              <p class="mt-1 text-xs text-muted-foreground">原始证据</p>
              <pre
                class="mt-0.5 max-h-32 overflow-auto rounded bg-muted p-2 text-xs break-words whitespace-pre-wrap"
              >{{ formatRawValue(suggestion.evidence) }}</pre>
              <p class="mt-1 text-xs text-muted-foreground">
                建议于 {{ formatTimestamp(suggestion.created_at) }}
              </p>
            </li>
          </ul>
        </section>
      </template>
    </div>
  </div>
</template>
