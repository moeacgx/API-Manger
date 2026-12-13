<script setup lang="ts">
import { computed } from 'vue'
import { LoaderCircle, Star } from '@lucide/vue'
import { Button } from '@/components/ui/button'
import type { FavoriteStatus } from '@/composables/useFavorites'

// 个人收藏只属于当前会话用户，所有者由服务端决定。
// 收藏不改变站点的收录、授权、分类、上架、试测或下游同步。
const props = defineProps<{
  siteName: string
  status: FavoriteStatus
  pending?: boolean
  iconOnly?: boolean
}>()

const emit = defineEmits<{ add: []; remove: [] }>()

const favorited = computed(() => props.status === 'favorited')

const label = computed(() =>
  favorited.value ? `取消收藏站点 ${props.siteName}` : `收藏站点 ${props.siteName}`,
)

const hint = computed(() => {
  if (favorited.value) return '已在你的收藏里；再次点击取消收藏，不影响站点收录或授权'
  if (props.status === 'unknown') return '收藏状态未确认（收藏列表还没读完）；点击收藏，重复收藏不会出错'
  return '加入你的个人收藏；不影响站点收录或授权'
})

function onClick() {
  if (props.pending) return
  if (favorited.value) emit('remove')
  else emit('add')
}
</script>

<template>
  <Button
    type="button"
    variant="ghost"
    size="sm"
    :aria-label="label"
    :aria-pressed="iconOnly && status === 'unknown' ? undefined : favorited"
    :aria-busy="pending ? 'true' : undefined"
    :title="hint"
    :disabled="pending"
    @click="onClick"
  >
    <LoaderCircle v-if="pending" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
    <Star v-else :class="favorited ? 'fill-current' : ''" aria-hidden="true" />
    <span v-if="!iconOnly">{{ favorited ? '已收藏' : '收藏' }}</span>
  </Button>
</template>
