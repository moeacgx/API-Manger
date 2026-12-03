<script setup lang="ts">
import { computed } from 'vue'
import { LogOut, Network, UserRound } from '@lucide/vue'
import type { SessionUser } from '@/api/auth'
import { Button } from '@/components/ui/button'
import { APP_PAGES, pagesForRole, type AppPage } from '@/lib/app-pages'
import { describeRole } from '@/lib/auth-text'

const props = defineProps<{ page: AppPage; user: SessionUser }>()
const emit = defineEmits<{ navigate: [page: AppPage]; logout: [] }>()

const current = computed(() => APP_PAGES.find((item) => item.id === props.page) ?? APP_PAGES[0]!)
// 导航只列出服务端角色可见的页面：隐藏入口只是辅助，授权始终由后端裁决。
const pages = computed(() => pagesForRole(props.user.role))
// 目录、入库、设置、模型测试、财务核对与流量历史都是密集表格页，需要更宽的版心；运行状态页保持阅读宽度。
const mainWidth = computed(() =>
  ['catalog', 'intake', 'setup', 'quality', 'finance', 'traffic', 'operations', 'ops-assistant'].includes(props.page)
    ? 'max-w-7xl'
    : 'max-w-4xl',
)
</script>

<template>
  <div class="min-h-dvh md:grid md:grid-cols-[15rem_minmax(0,1fr)]">
    <a
      href="#main"
      class="sr-only focus:not-sr-only focus:fixed focus:top-3 focus:left-3 focus:z-50 focus:rounded-md focus:bg-primary focus:px-4 focus:py-2 focus:text-primary-foreground"
    >
      跳到主要内容
    </a>

    <aside
      class="flex flex-wrap items-center justify-between border-b bg-sidebar md:sticky md:top-0 md:h-dvh md:flex-col md:items-stretch md:justify-start md:border-r md:border-b-0"
    >
      <div class="flex items-center gap-3 px-4 py-3 md:px-5 md:py-5">
        <span class="grid size-9 shrink-0 place-items-center rounded-md bg-primary text-primary-foreground">
          <Network class="size-5" aria-hidden="true" />
        </span>
        <div class="leading-tight">
          <p class="font-semibold">API-Manger</p>
          <p class="text-xs text-muted-foreground">管理端</p>
        </div>
      </div>
      <nav aria-label="主导航" class="order-last w-full px-2 pb-2 md:order-none md:w-auto md:flex-1 md:px-3 md:pb-4">
        <ul class="space-y-1">
          <li v-for="item in pages" :key="item.id">
            <!-- 当前页用 aria-current 标记；其它页面是可用的切换按钮，不放没有反应的入口。 -->
            <span
              v-if="item.id === page"
              aria-current="page"
              class="flex min-h-11 items-center gap-2 rounded-md bg-accent px-3 text-sm font-medium text-accent-foreground"
            >
              <component :is="item.icon" class="size-4" aria-hidden="true" />
              {{ item.label }}
            </span>
            <button
              v-else
              type="button"
              class="flex min-h-11 w-full items-center gap-2 rounded-md px-3 text-left text-sm font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground"
              @click="emit('navigate', item.id)"
            >
              <component :is="item.icon" class="size-4" aria-hidden="true" />
              {{ item.label }}
            </button>
          </li>
        </ul>
      </nav>
      <!-- 角色来自服务端会话，只用于展示：浏览器不会据此认可任何实例操作，授权始终由后端判定。 -->
      <div class="flex items-center gap-2 px-4 py-2 md:border-t md:px-5 md:py-4">
        <UserRound class="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
        <div class="min-w-0 text-sm leading-tight">
          <p class="truncate font-medium">{{ user.login }}</p>
          <p class="text-xs text-muted-foreground">{{ describeRole(user.role) }}</p>
        </div>
        <Button variant="ghost" size="sm" class="ml-1 md:ml-auto" @click="emit('logout')">
          <LogOut aria-hidden="true" />
          退出登录
        </Button>
      </div>
    </aside>

    <div class="min-w-0">
      <main
        id="main"
        tabindex="-1"
        class="mx-auto w-full px-4 py-6 md:px-8 md:py-10"
        :class="mainWidth"
      >
        <h1 class="mb-6 text-2xl font-semibold tracking-tight">{{ current.label }}</h1>
        <slot />
      </main>
    </div>
  </div>
</template>
