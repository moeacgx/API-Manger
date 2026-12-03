import type { Component } from 'vue'
import { Activity, Banknote, FlaskConical, FolderTree, History, LayoutDashboard, MessageSquare, Settings, Tags } from '@lucide/vue'

// 入库页承载规则、只读预览与试测队列，与目录页分开展示但共用同一后端资格口径。
// 财务核对与流量历史是两个独立只读页：前者不是尚未实现的完整运营首页，
// 后者也不是稳定性排行；两者都只读取各自服务端已授权的登记目标。
// 运营助手是独立的只读问答页：目前只支持已登记的目录试测，不是标签助手，也不执行任何业务操作。
export type AppPage =
  | 'readiness'
  | 'operations'
  | 'ops-assistant'
  | 'catalog'
  | 'intake'
  | 'quality'
  | 'finance'
  | 'traffic'
  | 'setup'

export interface AppPageItem {
  id: AppPage
  label: string
  icon: Component
  /** 仅辅助：只对该服务端角色显示入口；直接访问、降权与 403 仍由服务端裁决。 */
  showForRole?: string
}

// 导航只放已经可用的页面：新页面上线时再在这里加入。
export const APP_PAGES: AppPageItem[] = [
  { id: 'readiness', label: '运行状态', icon: Activity },
  // 运营首页是只读入口：默认登录落点仍是“运行状态”，财务完整性仍以“财务核对”页为准。
  { id: 'operations', label: '运营首页', icon: LayoutDashboard },
  // 运营助手：只读问答，依据已核验的目录试测证据；不预览、不审批、不写入。
  { id: 'ops-assistant', label: '运营助手', icon: MessageSquare },
  { id: 'catalog', label: '渠道与分组', icon: FolderTree },
  { id: 'intake', label: '渠道入库', icon: Tags },
  { id: 'quality', label: '模型测试', icon: FlaskConical },
  { id: 'finance', label: '财务核对', icon: Banknote },
  { id: 'traffic', label: '流量历史', icon: History },
  { id: 'setup', label: '设置', icon: Settings, showForRole: 'administrator' },
]

export const DEFAULT_PAGE: AppPage = 'readiness'

/**
 * 登录后“回到哪里”只允许是上面登记过的内部页面。
 * 不接受 URL、路径或任何调用者给的跳转目标：未知值一律回到默认页。
 */
export function resolveLandingPage(candidate: unknown, role?: string): AppPage {
  const found = APP_PAGES.find((item) => item.id === candidate)
  if (!found) return DEFAULT_PAGE
  if (found.showForRole && found.showForRole !== role) return DEFAULT_PAGE
  return found.id
}

/** 导航里展示的页面：隐藏无权入口只是辅助，不构成授权。 */
export function pagesForRole(role: string): AppPageItem[] {
  return APP_PAGES.filter((item) => !item.showForRole || item.showForRole === role)
}
