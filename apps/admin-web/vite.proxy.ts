// 开发/预览代理目标的解析与校验。
// 错误信息不回显原始输入：URL 里可能夹带账号密码，不能写进日志。

export const DEFAULT_PROXY_TARGET = 'http://127.0.0.1:8080'

export class ProxyTargetError extends Error {
  constructor(message: string) {
    super(message)
    this.name = 'ProxyTargetError'
  }
}

export function resolveProxyTarget(raw: string | undefined): string {
  const value = raw?.trim()
  if (!value) return DEFAULT_PROXY_TARGET

  let url: URL
  try {
    url = new URL(value)
  } catch {
    throw new ProxyTargetError('ADMIN_API_PROXY_TARGET 不是有效的 URL，应形如 http://127.0.0.1:8080')
  }

  if (url.protocol !== 'http:' && url.protocol !== 'https:') {
    throw new ProxyTargetError('ADMIN_API_PROXY_TARGET 只支持 http 或 https 协议')
  }
  if (url.username || url.password) {
    throw new ProxyTargetError('ADMIN_API_PROXY_TARGET 不允许在 URL 中携带账号或密码')
  }
  if ((url.pathname !== '/' && url.pathname !== '') || url.search || url.hash) {
    throw new ProxyTargetError('ADMIN_API_PROXY_TARGET 只能是协议、主机和端口，不含路径、查询或片段')
  }

  return url.origin
}
