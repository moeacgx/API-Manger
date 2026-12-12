<script setup lang="ts">
import { LoaderCircle } from '@lucide/vue'
import type { PreviewState } from '@/composables/useTaxonomyPreview'

// 只读分类预览区域：只显示当前分组、分组与政策版本、已填充的规则文字和固定提醒。
// 不渲染原始 DTO、外部证据正文或链接，也不在客户端再次替换模板变量。
defineProps<{ state: PreviewState }>()
</script>

<template>
  <section aria-label="分类变量预览" class="mt-2 rounded-md border bg-background p-3 text-sm">
    <p class="text-xs font-medium text-foreground">分类变量预览</p>

    <p v-if="state.phase === 'loading'" role="status" class="mt-1 flex items-center gap-2 text-sm text-muted-foreground">
      <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
      正在读取分类预览…
    </p>
    <p v-else-if="state.phase === 'forbidden'" class="mt-1 text-sm text-danger">
      没有读取分类预览的权限。
    </p>
    <p v-else-if="state.phase === 'stale'" class="mt-1 text-sm text-warning">
      分组或政策版本已变化，分类预览已作废；请重新读取后再预览。
    </p>
    <p v-else-if="state.phase === 'empty'" class="mt-1 text-sm text-muted-foreground">
      预览没有返回可展示的内容。
    </p>
    <p v-else-if="state.phase === 'error'" class="mt-1 text-sm text-danger">
      分类预览暂时无法读取。
    </p>

    <template v-else-if="state.phase === 'ready' && state.view">
      <p class="mt-1 text-sm text-foreground">
        分组：{{ state.view.groupName }} · 分组版本 v{{ state.view.groupVersion }} · 政策 v{{ state.view.policyVersion }}
      </p>
      <p class="mt-1 text-xs text-warning">仅预览、不是实测；不会确认分类、写入证据或加入试测。</p>
      <ul class="mt-2 space-y-2">
        <li v-for="item in state.view.instructions" :key="`${item.kind}:${item.key}`">
          <p class="text-xs text-muted-foreground">
            {{ item.kind === 'category' ? '分类' : '标签' }}
            <code class="break-all">{{ item.key }}</code>
            · v{{ item.ruleVersion }}
          </p>
          <p class="mt-0.5 text-sm break-words whitespace-pre-wrap text-foreground">{{ item.text }}</p>
        </li>
      </ul>
    </template>

    <p v-else class="mt-1 text-sm text-muted-foreground">尚未读取分类预览。</p>
  </section>
</template>
