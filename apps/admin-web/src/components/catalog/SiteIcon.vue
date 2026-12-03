<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { siteInitial } from '@/lib/discovery-format'
import { siteIconRevision, siteIconSrc } from '@/lib/site-icon-refresh'

// 已收录、未收录列表、站点详情与收藏共用：优先服务端同源图标（image/png），
// 取不到时回退站名首字。图标只是辅助识别，站名与域名仍由旁边的文字提供，
// 也不用图标判断站点身份或可信度。
// 管理员保存站点图标后，本地刷新次数变化会让这里重新请求同一个同源地址。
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

const src = computed(() => siteIconSrc(props.siteId))
const revision = computed(() => siteIconRevision(props.siteId))

watch([() => props.siteId, revision], () => {
  // 换站点或图标刚被保存：重新尝试加载，不沿用上一次的失败。
  failed.value = false
})
</script>

<template>
  <span
    class="grid shrink-0 place-items-center overflow-hidden rounded-md border bg-muted text-sm font-semibold text-foreground"
    :class="sizeClass"
    aria-hidden="true"
  >
    <img
      v-if="!failed"
      :src="src"
      alt=""
      class="size-full object-contain"
      loading="lazy"
      decoding="async"
      @error="failed = true"
    />
    <template v-else>{{ siteInitial(name) }}</template>
  </span>
</template>
