<script setup lang="ts">
import { computed } from 'vue'
import { Box } from '@lucide/vue'
import openai from '@/assets/model-logos/openai.png'
import claude from '@/assets/model-logos/claude-color.png'
import gemini from '@/assets/model-logos/gemini-color.png'
import deepseek from '@/assets/model-logos/deepseek-color.png'
import grok from '@/assets/model-logos/grok.png'
import glm from '@/assets/model-logos/zhipu-color.png'
import qwen from '@/assets/model-logos/qwen-color.png'
import doubao from '@/assets/model-logos/doubao-color.png'

const props = defineProps<{ model: string; vendor: string | null }>()
const brands = [
  { vendor: /^(openai|chatgpt)$/i, prefix: /^(gpt|chatgpt|codex|o[134]|dall-e|sora)/i, src: openai },
  { vendor: /^(anthropic|claude)$/i, prefix: /^claude/i, src: claude },
  { vendor: /^(google|gemini|google deepmind)$/i, prefix: /^(gemini|gemma|imagen|veo)/i, src: gemini },
  { vendor: /^(deepseek|深度求索)$/i, prefix: /^deepseek/i, src: deepseek },
  { vendor: /^(xai|x\.ai|grok)$/i, prefix: /^grok/i, src: grok },
  { vendor: /^(zhipu|zhipuai|z\.ai|智谱|glm)$/i, prefix: /^(glm|chatglm)/i, src: glm },
  { vendor: /^(alibaba|aliyun|qwen|阿里云|通义千问)$/i, prefix: /^qwen/i, src: qwen },
  { vendor: /^(doubao|bytedance|豆包)$/i, prefix: /^doubao/i, src: doubao },
]
const logo = computed(() => {
  const family = props.model.split('/').at(-1) ?? ''
  return brands.find(b => b.vendor.test(props.vendor?.trim() ?? ''))?.src
    ?? brands.find(b => b.prefix.test(family))?.src
})
</script>

<template>
  <span class="grid size-10 shrink-0 place-items-center rounded-xl border" :class="logo === openai ? 'bg-slate-900' : 'bg-white'" aria-hidden="true">
    <img v-if="logo" :src="logo" alt="" class="size-7 object-contain" decoding="async" />
    <Box v-else class="size-5 text-slate-500" />
  </span>
</template>
