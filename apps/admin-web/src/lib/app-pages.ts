import type { Component } from 'vue'
import { Activity, FolderTree } from '@lucide/vue'

export type AppPage = 'readiness' | 'catalog'

export interface AppPageItem {
  id: AppPage
  label: string
  icon: Component
}

// 导航只放已经可用的页面：新页面上线时再在这里加入。
export const APP_PAGES: AppPageItem[] = [
  { id: 'readiness', label: '运行状态', icon: Activity },
  { id: 'catalog', label: '渠道与分组', icon: FolderTree },
]
