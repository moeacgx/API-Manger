import type { Component } from 'vue'
import { Activity, FolderTree, Tags } from '@lucide/vue'

// 入库页承载规则、只读预览与试测队列，与目录页分开展示但共用同一后端资格口径。
export type AppPage = 'readiness' | 'catalog' | 'intake'

export interface AppPageItem {
  id: AppPage
  label: string
  icon: Component
}

// 导航只放已经可用的页面：新页面上线时再在这里加入。
export const APP_PAGES: AppPageItem[] = [
  { id: 'readiness', label: '运行状态', icon: Activity },
  { id: 'catalog', label: '渠道与分组', icon: FolderTree },
  { id: 'intake', label: '渠道入库', icon: Tags },
]

export const DEFAULT_PAGE: AppPage = 'readiness'

/**
 * 登录后“回到哪里”只允许是上面登记过的内部页面。
 * 不接受 URL、路径或任何调用者给的跳转目标：未知值一律回到默认页。
 */
export function resolveLandingPage(candidate: unknown): AppPage {
  return APP_PAGES.find((item) => item.id === candidate)?.id ?? DEFAULT_PAGE
}
