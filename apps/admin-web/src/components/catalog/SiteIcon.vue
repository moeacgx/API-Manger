<script setup lang="ts">
import { ref, watch } from 'vue'
import { siteIconUrl } from '@/api/sources'
import { siteInitial } from '@/lib/discovery-format'

// 已收录、未收录列表和抽屉共用：优先服务端同源图标（image/png），
// 取不到时回退站名首字。图标只是辅助识别，站名与域名仍由旁边的文字提供，
// 也不用图标判断站点身份或可信度。
const props = withDefaults(
  defineProps<{
    siteId: string
    name: string
    /** Tailwind 尺寸类，默认 40px。 */
    sizeClass?: string
  }>(),
  { sizeClass: 'size-10' },
)

const failed = ref(false)

watch(
  () => props.siteId,
  () => {
    failed.value = false
  },
)
</script>

<template>
  <span
    class="grid shrink-0 place-items-center overflow-hidden rounded-md border bg-muted text-sm font-semibold text-foreground"
    :class="sizeClass"
    aria-hidden="true"
  >
    <img
      v-if="!failed"
      :src="siteIconUrl(siteId)"
      alt=""
      class="size-full object-contain"
      loading="lazy"
      decoding="async"
      @error="failed = true"
    />
    <template v-else>{{ siteInitial(name) }}</template>
  </span>
</template>
