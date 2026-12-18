import type { Component } from 'vue'
import { Activity, Banknote, FlaskConical, FolderTree, History, LayoutDashboard, MessageSquare, Settings, Tags } from '@lucide/vue'

// 入库页承载规则、只读预览与试测队列，与目录页分开展示但共用同一后端资格口径。
// 财务核对与流量历史是两个独立只读页：前者不是尚未实现的完整运营首页，
// 后者也不是稳定性排行；两者都只读取各自服务端已授权的登记目标。
// 运营助手是独立工作台：顶栏一级入口，内部切换对话、运行历史、知识库与 Agent 设置；
// 它目前只解释已登记的目录试测，不执行任何业务操作（审批仍走已有待确认任务）。
// 渠道管理复用目录的站点收录/详情/来源/配置能力，是独立页面，不是安装设置。
export type AppPage =
  | 'operations'
  | 'catalog'
  | 'quality'
  | 'intake'
  | 'traffic'
  | 'traffic-history'
  | 'channels'
  | 'finance'
  | 'ops-assistant'
  | 'readiness'
  | 'setup'

export interface AppPageItem {
  id: AppPage
  /** 顶部导航上的文字；与页面标题分开，导航可更短。 */
  label: string
  /** 页面标题（h1）；缺省时与 label 相同。 */
  title: string
  icon: Component
  /** 仅辅助：只对该服务端角色显示入口；直接访问、降权与 403 仍由服务端裁决。 */
  showForRole?: string
}

// 导航只放已经可用的页面：新页面上线时再在这里加入。
// 顺序与演示外壳一致：首页、渠道与分组、模型测试、渠道入库、线上运营、渠道管理。
export const APP_PAGES: AppPageItem[] = [
  // 首页即运营首页：待办、最近上新与常用分组成本；登录后的默认落点。
  { id: 'operations', label: '首页', title: '系统一览', icon: LayoutDashboard },
  { id: 'catalog', label: '渠道与分组', title: '渠道与分组', icon: FolderTree },
  { id: 'quality', label: '模型测试', title: '模型测试', icon: FlaskConical },
  { id: 'intake', label: '渠道入库', title: '渠道入库', icon: Tags },
  // 线上运营默认展示当前流量历史；财务核对与运营助手是它区内的次级入口。
  { id: 'traffic', label: '线上运营', title: '线上运营', icon: History },
  { id: 'traffic-history', label: '流量历史', title: '流量历史', icon: History },
  { id: 'channels', label: '渠道管理', title: '渠道管理', icon: FolderTree },
  { id: 'finance', label: '财务核对', title: '财务核对', icon: Banknote },
  { id: 'ops-assistant', label: '运营助手', title: '运营助手', icon: MessageSquare },
  { id: 'setup', label: '设置', title: '设置', icon: Settings, showForRole: 'administrator' },
  // 运行状态不占主导航、不是默认页：只在账户菜单里作为排障入口按需打开。
  { id: 'readiness', label: '运行状态', title: '运行状态', icon: Activity },
]

/** 顶部七个一级入口：运营助手已从「线上运营」二级移出，独立成入口。 */
export const PRIMARY_PAGES: AppPage[] = [
  'operations',
  'catalog',
  'quality',
  'intake',
  'traffic',
  'ops-assistant',
  'channels',
]

/** 线上运营区内的次级入口：保留流量历史与财务核对。 */
export const OPERATIONS_PAGES: AppPage[] = ['traffic', 'traffic-history', 'finance']

/**
 * 模型测试证据卡片到「渠道管理」的一次性直达意图：只带精确站点 ID，不带站点名。
 * nonce 自增，同一目标重复点击也会重新触发；每个 nonce 只会被处理一次。
 */
export interface ChannelIntent {
  siteId: string
  intent: 'groups' | 'edit'
  nonce: number
}

export const DEFAULT_PAGE: AppPage = 'operations'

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

/** 当前页所属的一级入口；线上运营的三个页面都归到“线上运营”。 */
export function primaryPageOf(page: AppPage): AppPage {
  return OPERATIONS_PAGES.includes(page) ? 'traffic' : page
}

/**
 * 顶部入口是否显示为当前项。线上运营区内由次级导航标记具体页面，
 * 一级入口只加 aria-current="true"，保证整页只有一个 aria-current="page"。
 */
export function isPrimaryCurrent(item: AppPage, page: AppPage): boolean {
  return primaryPageOf(page) === item
}

/** 页面标题：导航文字较短，标题保持各自实际内容的名字。 */
export function pageTitle(page: AppPage): string {
  return APP_PAGES.find((item) => item.id === page)?.title ?? DEFAULT_PAGE
}
