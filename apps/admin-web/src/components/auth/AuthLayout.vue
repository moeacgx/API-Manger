<script setup lang="ts">
import { Network } from '@lucide/vue'
import ModelLineArt from './ModelLineArt.vue'
</script>

<template>
  <div class="min-h-dvh lg:grid lg:grid-cols-[minmax(0,1fr)_minmax(26rem,32rem)]">
    <a
      href="#auth-main"
      class="sr-only focus:not-sr-only focus:fixed focus:top-3 focus:left-3 focus:z-50 focus:rounded-md focus:bg-primary focus:px-4 focus:py-2 focus:text-primary-foreground"
    >
      跳到主要内容
    </a>

    <!-- 宽屏才显示的装饰栏：窄屏一屏只放表单。 -->
    <aside
      aria-hidden="true"
      class="hidden border-r bg-sidebar p-10 lg:flex lg:flex-col lg:justify-between"
    >
      <div class="flex items-center gap-3">
        <span class="grid size-9 place-items-center rounded-md bg-primary text-primary-foreground">
          <Network class="size-5" />
        </span>
        <span class="font-semibold">API-Manger</span>
      </div>
      <div class="grid place-items-center">
        <ModelLineArt />
      </div>
      <p class="max-w-sm text-sm text-muted-foreground">渠道、模型线路与入库规则，统一在这里管理。</p>
    </aside>

    <main
      id="auth-main"
      tabindex="-1"
      class="flex min-h-dvh flex-col justify-center px-5 py-8 sm:px-10 lg:min-h-0"
    >
      <div class="mx-auto w-full max-w-sm">
        <div class="mb-8 flex items-center gap-3 lg:hidden">
          <span class="grid size-9 shrink-0 place-items-center rounded-md bg-primary text-primary-foreground">
            <Network class="size-5" aria-hidden="true" />
          </span>
          <span class="font-semibold">API-Manger</span>
        </div>
        <slot />
      </div>
    </main>
  </div>
</template>
