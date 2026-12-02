import { describe, expect, it } from 'vitest'
import { DEFAULT_PROXY_TARGET, ProxyTargetError, resolveProxyTarget } from './vite.proxy'

describe('resolveProxyTarget', () => {
  it('未配置或为空白时使用默认的 127.0.0.1:8080', () => {
    expect(resolveProxyTarget(undefined)).toBe(DEFAULT_PROXY_TARGET)
    expect(resolveProxyTarget('')).toBe('http://127.0.0.1:8080')
    expect(resolveProxyTarget('   ')).toBe('http://127.0.0.1:8080')
  })

  it('接受 http 与 https 源地址，并规范化末尾斜杠和空白', () => {
    expect(resolveProxyTarget(' http://localhost:9000/ ')).toBe('http://localhost:9000')
    expect(resolveProxyTarget('https://api.internal.example')).toBe('https://api.internal.example')
  })

  it.each([
    ['不是 URL', 'not a url'],
    ['非 http(s) 协议', 'ftp://127.0.0.1:8080'],
    ['包含账号密码', 'http://admin:s3cret-value@127.0.0.1:8080'],
    ['包含路径', 'http://127.0.0.1:8080/api'],
    ['包含查询', 'http://127.0.0.1:8080/?token=abc'],
    ['包含片段', 'http://127.0.0.1:8080/#frag'],
  ])('拒绝%s', (_name, value) => {
    expect(() => resolveProxyTarget(value)).toThrow(ProxyTargetError)
  })

  it('错误信息不回显原始输入，避免泄露账号密码或令牌', () => {
    for (const value of ['http://admin:s3cret-value@127.0.0.1:8080', 'http://127.0.0.1:8080/?token=abc']) {
      try {
        resolveProxyTarget(value)
        expect.unreachable('应当抛出 ProxyTargetError')
      } catch (error) {
        const message = (error as Error).message
        expect(message).not.toContain('s3cret-value')
        expect(message).not.toContain('token=abc')
      }
    }
  })
})
