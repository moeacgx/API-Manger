<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { RefreshCw, Save } from '@lucide/vue'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { fetchPlanDefaults, savePlanDefaults, QualityApiError, type PlanDefaults } from '@/api/quality'

const fields = [
  { key: 'rounds', label: '试测轮数', min: 1, max: 20 },
  { key: 'interval_seconds', label: '轮间隔（秒）', min: 1, max: 86400 },
  { key: 'minimum_observation_seconds', label: '最短观察期（秒）', min: 0, max: 604800 },
] as const
const draft = ref({ rounds: '', interval_seconds: '', minimum_observation_seconds: '' })
const saved = ref<PlanDefaults | null>(null)
const busy = ref(false)
const error = ref('')
const notice = ref('')
const stale = ref(false)

async function update(write = false) {
  if (busy.value) return
  error.value = notice.value = ''
  let input: PlanDefaults | undefined
  if (write) {
    if (!saved.value || stale.value) return
    input = { ...saved.value }
    for (const f of fields) {
      const raw = draft.value[f.key].trim()
      if (!/^\d+$/.test(raw) || Number(raw) < f.min || Number(raw) > f.max) {
        error.value = `${f.label}须为 ${f.min} 至 ${f.max} 的整数。`
        return
      }
      input[f.key] = Number(raw)
    }
  }
  busy.value = true
  try {
    const result = input ? await savePlanDefaults(input) : await fetchPlanDefaults()
    if (input && result.revision !== input.revision + 1) throw new QualityApiError('invalid_response')
    for (const f of fields) draft.value[f.key] = String(result[f.key])
    saved.value = result
    stale.value = false
    if (input) notice.value = '已保存，新建试测方案时生效。'
  } catch (cause) {
    stale.value = true
    error.value = cause instanceof QualityApiError && cause.kind === 'conflict'
      ? '其他窗口已更新参数，请重新读取后再编辑。'
      : cause instanceof QualityApiError && cause.kind === 'forbidden'
        ? '当前账号没有管理全局参数的权限。'
        : write ? '保存结果未确认，请重新读取核对。' : '无法读取试测默认值，请核对服务和迁移 243 后重试。'
  } finally { busy.value = false }
}
onMounted(() => void update())
</script>

<template>
  <form class="space-y-3 rounded-lg border bg-card p-4 text-sm" aria-label="全局试测默认值" :aria-busy="busy" @submit.prevent="update(true)">
    <header class="flex flex-wrap items-center justify-between gap-2">
      <h3 class="font-semibold">新建试测方案默认值</h3>
      <Button type="button" size="sm" variant="ghost" :disabled="busy" @click="update()"><RefreshCw aria-hidden="true" />重新读取</Button>
    </header>
    <p class="text-xs text-muted-foreground">仅用于「模型测试」新建方案。已有方案保留自己的参数，保存默认值不会启动试测。</p>
    <fieldset v-if="saved" :disabled="busy || stale" class="grid gap-3 sm:grid-cols-3">
      <label v-for="f in fields" :key="f.key" class="grid gap-1">{{ f.label }}
        <Input v-model="draft[f.key]" inputmode="numeric" autocomplete="off" />
        <span class="text-xs text-muted-foreground">{{ f.min }}–{{ f.max }}</span>
      </label>
    </fieldset>
    <p v-if="error" role="alert" class="text-danger">{{ error }}</p>
    <div class="flex items-center justify-between gap-3">
      <p role="status">{{ busy ? '正在处理…' : notice }}</p>
      <Button v-if="saved" type="submit" size="sm" :disabled="busy || stale"><Save aria-hidden="true" />保存默认值</Button>
    </div>
  </form>
</template>
