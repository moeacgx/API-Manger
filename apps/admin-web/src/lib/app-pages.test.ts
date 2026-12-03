import { describe, expect, it } from 'vitest'
import { APP_PAGES, DEFAULT_PAGE, pagesForRole, resolveLandingPage } from './app-pages'

describe('组合后的导航与角色边界', () => {
  it('同时保留运行状态、目录、入库、模型测试及设置入口', () => {
    expect(APP_PAGES.map((page) => page.id)).toEqual([
      'readiness', 'catalog', 'intake', 'quality', 'setup',
    ])
    expect(pagesForRole('administrator').map((page) => page.id)).toContain('setup')
  })

  it('普通读者可返回模型测试，但设置入口与降权后返回仍被过滤', () => {
    expect(pagesForRole('reader').map((page) => page.id)).toContain('quality')
    expect(pagesForRole('reader').map((page) => page.id)).not.toContain('setup')
    expect(resolveLandingPage('quality', 'reader')).toBe('quality')
    expect(resolveLandingPage('setup', 'reader')).toBe(DEFAULT_PAGE)
    expect(resolveLandingPage('setup', 'administrator')).toBe('setup')
  })

  it('新增入口不放开任意路径或外部URL作为登录返回值', () => {
    for (const value of ['/quality', 'https://foreign.invalid', '__proto__', null]) {
      expect(resolveLandingPage(value, 'administrator')).toBe(DEFAULT_PAGE)
    }
  })
})
