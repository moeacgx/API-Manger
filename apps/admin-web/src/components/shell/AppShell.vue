<script setup lang="ts">
import { Activity, Network } from '@lucide/vue'
</script>

<template>
  <div class="min-h-dvh md:grid md:grid-cols-[15rem_minmax(0,1fr)]">
    <a
      href="#main"
      class="sr-only focus:not-sr-only focus:fixed focus:top-3 focus:left-3 focus:z-50 focus:rounded-md focus:bg-primary focus:px-4 focus:py-2 focus:text-primary-foreground"
    >
      跳到主要内容
    </a>

    <aside class="border-b bg-sidebar md:sticky md:top-0 md:h-dvh md:border-r md:border-b-0">
      <div class="flex items-center gap-3 px-4 py-3 md:px-5 md:py-5">
        <span class="grid size-9 shrink-0 place-items-center rounded-md bg-primary text-primary-foreground">
          <Network class="size-5" aria-hidden="true" />
        </span>
        <div class="leading-tight">
          <p class="font-semibold">API-Manger</p>
          <p class="text-xs text-muted-foreground">管理端</p>
        </div>
      </div>
      <!-- 目前只有一个页面：用当前位置标记，不放点击后没有反应的入口。功能上线时再逐项加入链接。 -->
      <nav aria-label="主导航" class="px-2 pb-2 md:px-3 md:pb-4">
        <ul>
          <li>
            <span
              aria-current="page"
              class="flex min-h-11 items-center gap-2 rounded-md bg-accent px-3 text-sm font-medium text-accent-foreground"
            >
              <Activity class="size-4" aria-hidden="true" />
              运行状态
            </span>
          </li>
        </ul>
      </nav>
    </aside>

    <div class="min-w-0">
      <main id="main" tabindex="-1" class="mx-auto w-full max-w-4xl px-4 py-6 md:px-8 md:py-10">
        <h1 class="mb-6 text-2xl font-semibold tracking-tight">运行状态</h1>
        <slot />
      </main>
    </div>
  </div>
</template>
