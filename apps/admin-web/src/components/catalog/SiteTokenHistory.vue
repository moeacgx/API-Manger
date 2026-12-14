<script setup lang="ts">
import { ref, shallowRef, watch } from 'vue'
import { CatalogApiError, fetchTokenHistory, type TokenHistory } from '@/api/catalog'
import { Button } from '@/components/ui/button'
import { describeCatalogError } from '@/lib/catalog-error'
import { formatTimestamp } from '@/lib/catalog-format'
import CatalogPagination from './CatalogPagination.vue'

const props = defineProps<{ siteId: string; accountId: string; configured: boolean }>()
const limit = 10
const page = ref(1)
const retry = ref(0)
const result = shallowRef<TokenHistory | null>(null)
const error = ref('')

watch([() => props.siteId, () => props.accountId, page, retry], async ([site, account, target], _, cleanup) => {
  const controller = new AbortController()
  cleanup(() => controller.abort())
  result.value = null
  error.value = ''
  try {
    const data = await fetchTokenHistory(site, account, target, limit, { signal: controller.signal })
    if (controller.signal.aborted) return
    if (data.site_id !== site || data.account_id !== account || data.page !== target || data.limit !== limit ||
      !Number.isSafeInteger(data.total) || data.total < 0 || typeof data.mapped !== 'boolean' || (!data.mapped && data.total) ||
      !Array.isArray(data.items) || data.items.length !== Math.min(limit, Math.max(0, data.total - (target - 1) * limit)) ||
      data.items.some(row => typeof row.enabled_at_export !== 'boolean' || !Array.isArray(row.selected_models) || !Array.isArray(row.linked_groups))) {
      throw new CatalogApiError('invalid_response')
    }
    if (target > 1 && !data.items.length) page.value = 1
    else result.value = data
  } catch (reason) {
    if (!controller.signal.aborted) error.value = describeCatalogError(reason).title
  }
}, { immediate: true })
</script>

<template>
  <section class="space-y-3 text-sm" aria-label="账号令牌历史">
    <p class="rounded-md bg-muted px-3 py-2">仅本地历史记录 · {{ configured ? '上游尚未同步' : '尚未接入登录' }}。每次 APW 导出单独记录，历史组和模型不代表当前权限。</p>
    <p v-if="error" role="alert" class="text-destructive">历史读取失败：{{ error }} <Button size="sm" variant="outline" @click="retry++">重试</Button></p>
    <p v-else-if="!result" role="status">正在读取令牌历史…</p>
    <p v-else-if="!result.mapped">没有可确认归属于此站点和账号的 APW 渠道映射。</p>
    <p v-else-if="!result.total">该账号没有可核实的本地令牌历史记录，上游情况未知。</p>
    <template v-else>
      <ul class="divide-y rounded-lg border">
        <li v-for="(row, index) in result.items" :key="index" class="grid gap-2 p-3 md:grid-cols-[12rem_1fr_1.5fr]">
          <div><strong>{{ row.enabled_at_export ? '导出时启用' : '导出时停用' }}</strong>
            <p class="text-xs text-muted-foreground">APW 导出 {{ formatTimestamp(row.exported_at) }}</p>
          </div>
          <div>历史关联组：{{ row.linked_groups.join('、') || '未确认' }}
            <p v-if="row.recorded_group_name" class="text-xs text-muted-foreground">归档原组名：{{ row.recorded_group_name }}</p>
          </div>
          <div>历史主模型：{{ row.main_model || '未记录' }}<p class="text-xs text-muted-foreground">历史选定模型：{{ row.selected_models.join('、') || '未记录' }}</p></div>
        </li>
      </ul>
      <CatalogPagination :page="page" :limit="limit" :count="result.items.length" :total="result.total" @page="page = $event" />
    </template>
  </section>
</template>
