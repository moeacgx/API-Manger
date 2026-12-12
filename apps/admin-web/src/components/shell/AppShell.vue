<script setup lang="ts">
import { computed, ref } from 'vue'
import { Activity, ChevronDown, LogOut, Settings, UserRound } from '@lucide/vue'
import { DropdownMenuContent, DropdownMenuItem, DropdownMenuPortal, DropdownMenuRoot, DropdownMenuTrigger } from 'reka-ui'
import type { SessionUser } from '@/api/auth'
import { Button } from '@/components/ui/button'
import {
  APP_PAGES,
  OPERATIONS_PAGES,
  PRIMARY_PAGES,
  isPrimaryCurrent,
  pageTitle,
  pagesForRole,
  type AppPage,
} from '@/lib/app-pages'
import { describeRole } from '@/lib/auth-text'

// hideTitle：页内已经用真正的页面级标题（例如模型详情把模型名作为 H1）时，
// 外壳不再重复渲染通用页名，避免同一屏幕出现两个页面标题。
const props = defineProps<{ page: AppPage; user: SessionUser; hideTitle?: boolean }>()
const emit = defineEmits<{ navigate: [page: AppPage]; logout: [] }>()

const byId = (id: AppPage) => APP_PAGES.find((item) => item.id === id)!
const primaryItems = computed(() => PRIMARY_PAGES.map(byId))
// 次导航显示各页自己的名字（流量历史/财务核对），而不是一级入口的简称。
const operationsItems = computed(() =>
  OPERATIONS_PAGES.map((id) => ({ id, label: pageTitle(id) })),
)

// 导航只列出服务端角色可见的页面：隐藏入口只是辅助，授权始终由后端裁决。
const canSeeSetup = computed(() => pagesForRole(props.user.role).some((item) => item.id === 'setup'))
const title = computed(() => pageTitle(props.page))

// 一级入口是纯按钮切换；线上运营区内再给一排次级入口标记具体页面。
const operationsActive = computed(() => (OPERATIONS_PAGES as AppPage[]).includes(props.page))

// 整页只有一个 aria-current="page"：线上运营区内由次级入口持有，
// 一级“线上运营”只标记为 aria-current="true"，说明当前在这个区。
function primaryCurrent(item: AppPage): 'page' | 'true' | undefined {
  if (!isPrimaryCurrent(item, props.page)) return undefined
  return operationsActive.value ? 'true' : 'page'
}

// 账户菜单：身份只读自服务端会话；运行状态是可选排障项，打开后才读取。
const accountOpen = ref(false)
function openReadiness() {
  accountOpen.value = false
  emit('navigate', 'readiness')
}
</script>

<template>
  <div class="flex min-h-dvh flex-col bg-background text-foreground">
    <a
      href="#main"
      class="sr-only focus:not-sr-only focus:fixed focus:top-3 focus:left-3 focus:z-50 focus:rounded-md focus:bg-primary focus:px-4 focus:py-2 focus:text-primary-foreground"
    >
      跳到主要内容
    </a>

    <header class="sticky top-0 z-40 border-b bg-card/95 backdrop-blur">
      <div class="mx-auto w-full max-w-[1440px] px-4 sm:px-6 lg:px-8">
        <!-- 宽屏一行放完；窄于 lg（1024px）时品牌与账户占第一行，导航换到第二行并只在自身横滑。
             807px 这类中屏放不下七个入口加账户操作，若仍强制单行，导航按钮会溢出自己的盒
             并压到账户区上；所以按容器实际可用宽度切换，而不是沿用更小的 md 断点。 -->
        <div class="flex min-w-0 flex-wrap items-center gap-x-3 lg:h-14 lg:flex-nowrap">
          <div class="flex min-w-0 shrink-0 items-center gap-2.5 py-3 lg:py-0">
            <span class="grid size-6 shrink-0 place-items-center rounded-[6px] bg-primary text-primary-foreground">
              <svg viewBox="0 0 20 20" class="size-3.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" aria-hidden="true">
                <path d="M4 5.5h12M4 10h8M4 14.5h11" />
              </svg>
            </span>
            <span class="truncate text-[15px] font-semibold tracking-[-0.01em]">API-Manger</span>
          </div>

          <!-- 一级导航紧跟品牌；窄屏换到第二行，横向滚动仅发生在导航内部。 -->
          <nav
            aria-label="主导航"
            class="order-last -mx-1 flex w-full min-w-0 gap-1 overflow-x-auto pb-2 lg:order-none lg:mx-0 lg:ml-2 lg:w-auto lg:flex-1 lg:items-center lg:gap-0.5 lg:overflow-visible lg:pb-0"
            style="scrollbar-width: none"
          >
            <button
              v-for="item in primaryItems"
              :key="item.id"
              type="button"
              class="shrink-0 rounded-md px-2.5 py-1 text-[12px] font-medium transition-colors lg:px-2.5 lg:py-1.5 lg:text-[13px]"
              :class="
                isPrimaryCurrent(item.id, page)
                  ? 'bg-accent text-accent-foreground'
                  : 'text-muted-foreground lg:hover:bg-secondary lg:hover:text-foreground'
              "
              :aria-current="primaryCurrent(item.id)"
              @click="emit('navigate', item.id)"
            >
              {{ item.label }}
            </button>
          </nav>

          <div class="ml-auto flex shrink-0 flex-wrap items-center justify-end gap-2 py-2 lg:py-0">
            <Button v-if="canSeeSetup" variant="ghost" size="sm" @click="emit('navigate', 'setup')">
              <Settings aria-hidden="true" />
              设置
            </Button>
            <DropdownMenuRoot v-model:open="accountOpen">
              <DropdownMenuTrigger as-child>
                <Button variant="outline" size="sm" class="max-w-[14rem] gap-2" aria-label="账户菜单">
                  <UserRound aria-hidden="true" />
                  <span class="truncate">{{ user.login }}</span>
                  <span class="hidden text-xs font-normal text-muted-foreground sm:inline">{{ describeRole(user.role) }}</span>
                  <ChevronDown aria-hidden="true" />
                </Button>
              </DropdownMenuTrigger>
              <DropdownMenuPortal>
                <DropdownMenuContent
                  :side-offset="6"
                  align="end"
                  class="z-50 min-w-56 rounded-md border bg-card p-1 text-foreground shadow-md"
                >
                  <div class="px-2 py-1.5 text-xs leading-5 text-muted-foreground">
                    <p class="truncate font-medium text-foreground">{{ user.login }}</p>
                    <p>{{ describeRole(user.role) }}</p>
                  </div>
                  <!-- 运行状态是可选排障项：不占主导航、不是默认页、启动不预取，点开才读。 -->
                  <DropdownMenuItem
                    class="flex cursor-pointer items-center gap-2 rounded-sm px-2 py-1.5 text-sm outline-none data-[highlighted]:bg-accent data-[highlighted]:text-accent-foreground"
                    @select="openReadiness"
                  >
                    <Activity aria-hidden="true" class="size-4" />
                    运行状态
                  </DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenuPortal>
            </DropdownMenuRoot>
            <Button variant="ghost" size="sm" @click="emit('logout')">
              <LogOut aria-hidden="true" />
              退出登录
            </Button>
          </div>

        </div>

        <!-- 线上运营区内的次导航：流量历史、财务核对；具体页面由这里标记 aria-current。 -->
        <nav
          v-if="operationsActive"
          aria-label="线上运营"
          class="-mt-px flex gap-4 overflow-x-auto pb-2 text-[13px]"
          style="scrollbar-width: none"
        >
          <button
            v-for="item in operationsItems"
            :key="item.id"
            type="button"
            class="shrink-0 border-b-2 px-0.5 pb-1 font-medium transition-colors"
            :class="
              page === item.id
                ? 'border-primary text-foreground'
                : 'border-transparent text-muted-foreground hover:text-foreground'
            "
            :aria-current="page === item.id ? 'page' : undefined"
            @click="emit('navigate', item.id)"
          >
            {{ item.label }}
          </button>
        </nav>
      </div>
    </header>

    <main id="main" tabindex="-1" class="mx-auto w-full max-w-[1440px] flex-1 px-4 py-6 sm:px-6 md:py-8 lg:px-8">
      <h1 v-if="!hideTitle" class="mb-6 text-[27px] font-semibold tracking-[-0.028em] sm:text-[32px]">{{ title }}</h1>
      <slot />
    </main>

    <footer class="border-t">
      <div class="mx-auto flex w-full max-w-[1440px] flex-col gap-1 px-4 py-5 text-[11px] leading-5 text-muted-foreground sm:flex-row sm:items-center sm:justify-between sm:px-6 lg:px-8">
        <p>API-Manger 管理端 · 只读展示服务端已授权的数据，写入操作需显式确认。</p>
        <p>金额与倍率以服务端返回的口径为准。</p>
      </div>
    </footer>
  </div>
</template>
