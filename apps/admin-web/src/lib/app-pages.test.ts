import { describe, expect, it } from 'vitest'
import {
  APP_PAGES,
  DEFAULT_PAGE,
  OPERATIONS_PAGES,
  PRIMARY_PAGES,
  isPrimaryCurrent,
  pageTitle,
  pagesForRole,
  primaryPageOf,
  resolveLandingPage,
} from './app-pages'

describe('组合后的导航与角色边界', () => {
  it('顶部一级入口包含独立的运营助手，顺序和文字一致', () => {
    expect(PRIMARY_PAGES).toEqual([
      'operations',
      'catalog',
      'quality',
      'intake',
      'traffic',
      'ops-assistant',
      'channels',
    ])
    const labels = PRIMARY_PAGES.map((id) => APP_PAGES.find((page) => page.id === id)!.label)
    expect(labels).toEqual(['首页', '渠道与分组', '模型测试', '渠道入库', '线上运营', '运营助手', '渠道管理'])
    // 导航文字与页面标题分开：首页进入后标题仍是“系统一览”。
    expect(APP_PAGES.find((page) => page.id === 'operations')!.label).toBe('首页')
    expect(pageTitle('operations')).toBe('系统一览')
    expect(pageTitle('channels')).toBe('渠道管理')
    // 财务核对、排障页和设置不占首屏；运营助手已从二级移出，独立占一项。
    for (const id of ['finance', 'readiness', 'setup'] as const) {
      expect(PRIMARY_PAGES).not.toContain(id)
    }
  })

  it('默认落点是首页（系统一览），运行状态不再是默认也不再主导航', () => {
    expect(DEFAULT_PAGE).toBe('operations')
    expect(pageTitle(DEFAULT_PAGE)).toBe('系统一览')
    expect(PRIMARY_PAGES).not.toContain('readiness')
    // 运行状态仍登记为可选排障页，可以按需打开并作为重新登录的合法落点。
    expect(resolveLandingPage('readiness', 'administrator')).toBe('readiness')
    expect(pagesForRole('administrator').map((page) => page.id)).toContain('readiness')
  })

  it('线上运营区包含报表、流量历史与财务核对；运营助手独立成一级入口', () => {
    expect(OPERATIONS_PAGES).toEqual(['traffic', 'traffic-history', 'finance'])
    for (const id of OPERATIONS_PAGES) {
      expect(primaryPageOf(id)).toBe('traffic')
      expect(isPrimaryCurrent('traffic', id)).toBe(true)
      expect(isPrimaryCurrent('catalog', id)).toBe(false)
    }
    expect(primaryPageOf('ops-assistant')).toBe('ops-assistant')
    expect(isPrimaryCurrent('ops-assistant', 'ops-assistant')).toBe(true)
    expect(isPrimaryCurrent('traffic', 'ops-assistant')).toBe(false)
    // 线上运营默认展示报表。
    expect(APP_PAGES.find((page) => page.id === 'traffic')!.label).toBe('线上运营')
    expect(pageTitle('traffic')).toBe('线上运营')
    expect(pageTitle('traffic-history')).toBe('流量历史')
    expect(pageTitle('finance')).toBe('财务核对')
    expect(pageTitle('ops-assistant')).toBe('运营助手')
    expect(primaryPageOf('channels')).toBe('channels')
  })

  it('普通读者可用模型测试、财务核对、流量历史与运营助手，但设置入口与降权后返回仍被过滤', () => {
    expect(pagesForRole('reader').map((page) => page.id)).toContain('quality')
    expect(pagesForRole('reader').map((page) => page.id)).toContain('finance')
    expect(pagesForRole('reader').map((page) => page.id)).toContain('traffic')
    expect(pagesForRole('reader').map((page) => page.id)).toContain('ops-assistant')
    expect(pagesForRole('reader').map((page) => page.id)).toContain('channels')
    expect(pagesForRole('reader').map((page) => page.id)).not.toContain('setup')
    expect(resolveLandingPage('quality', 'reader')).toBe('quality')
    expect(resolveLandingPage('finance', 'reader')).toBe('finance')
    expect(resolveLandingPage('traffic', 'reader')).toBe('traffic')
    expect(resolveLandingPage('ops-assistant', 'reader')).toBe('ops-assistant')
    expect(resolveLandingPage('channels', 'reader')).toBe('channels')
    expect(resolveLandingPage('operations', 'reader')).toBe('operations')
    expect(resolveLandingPage('setup', 'reader')).toBe(DEFAULT_PAGE)
    expect(resolveLandingPage('setup', 'administrator')).toBe('setup')
    expect(pagesForRole('administrator').map((page) => page.id)).toContain('setup')
  })

  it('新增入口不放开任意路径或外部URL作为登录返回值', () => {
    for (const value of ['/finance', '/traffic', '/operations', '/channels', 'https://foreign.invalid', '__proto__', null]) {
      expect(resolveLandingPage(value, 'administrator')).toBe(DEFAULT_PAGE)
    }
  })
})
