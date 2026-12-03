import { describe, expect, it } from 'vitest'
import { APP_PAGES, DEFAULT_PAGE, pagesForRole, resolveLandingPage } from './app-pages'

describe('组合后的导航与角色边界', () => {
  it('同时保留运行状态、目录、入库、模型测试、财务核对、流量历史及设置入口', () => {
    expect(APP_PAGES.map((page) => page.id)).toEqual([
      'readiness', 'operations', 'ops-assistant', 'catalog', 'intake', 'quality', 'finance', 'traffic', 'setup',
    ])
    // 运营助手是独立入口，不替换运行状态、运营首页或标签助手；登录落点不变。
    expect(APP_PAGES.find((page) => page.id === 'ops-assistant')?.label).toBe('运营助手')
    expect(pagesForRole('reader').map((page) => page.id)).toContain('ops-assistant')
    expect(resolveLandingPage('ops-assistant', 'reader')).toBe('ops-assistant')
    expect(resolveLandingPage('/ops/assistant', 'reader')).toBe(DEFAULT_PAGE)
    // 两个运营页用当前角色的导航文案注册，而不是当成尚未实现的完整运营首页或稳定性排行。
    expect(APP_PAGES.find((page) => page.id === 'finance')?.label).toBe('财务核对')
    expect(APP_PAGES.find((page) => page.id === 'traffic')?.label).toBe('流量历史')
    expect(APP_PAGES.find((page) => page.id === 'operations')?.label).toBe('运营首页')
    // 默认登录落点保持“运行状态”，运营首页不是默认页。
    expect(DEFAULT_PAGE).toBe('readiness')
    expect(pagesForRole('administrator').map((page) => page.id)).toContain('setup')
  })

  it('普通读者可使用财务核对与流量历史，但设置入口与降权后返回仍被过滤', () => {
    expect(pagesForRole('reader').map((page) => page.id)).toContain('quality')
    expect(pagesForRole('reader').map((page) => page.id)).toContain('finance')
    expect(pagesForRole('reader').map((page) => page.id)).toContain('traffic')
    expect(pagesForRole('reader').map((page) => page.id)).not.toContain('setup')
    expect(resolveLandingPage('quality', 'reader')).toBe('quality')
    expect(resolveLandingPage('finance', 'reader')).toBe('finance')
    expect(resolveLandingPage('traffic', 'reader')).toBe('traffic')
    expect(pagesForRole('reader').map((page) => page.id)).toContain('operations')
    expect(resolveLandingPage('operations', 'reader')).toBe('operations')
    expect(resolveLandingPage('setup', 'reader')).toBe(DEFAULT_PAGE)
    expect(resolveLandingPage('setup', 'administrator')).toBe('setup')
  })

  it('新增入口不放开任意路径或外部URL作为登录返回值', () => {
    for (const value of ['/finance', '/traffic', '/operations', 'https://foreign.invalid', '__proto__', null]) {
      expect(resolveLandingPage(value, 'administrator')).toBe(DEFAULT_PAGE)
    }
  })
})
