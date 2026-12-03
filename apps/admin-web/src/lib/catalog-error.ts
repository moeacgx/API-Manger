import { CatalogApiError } from '@/api/catalog'

export interface CatalogErrorCopy {
  title: string
  detail: string
}

// 错误说明面向管理员：说明发生了什么、下一步做什么。
// 只使用契约里的 error.message；凭据、驱动信息和请求原文一律不进入界面。
export function describeCatalogError(error: unknown): CatalogErrorCopy {
  if (error instanceof CatalogApiError) {
    switch (error.kind) {
      case 'unauthorized':
        return {
          title: '登录已失效',
          detail: '服务端不再认可当前会话。请重新登录后再试。',
        }
      case 'forbidden':
        return {
          title: '没有执行这个操作的权限',
          detail: '会话仍然有效，但服务端没有授予这次操作所需的权限。请联系管理员调整授权后再试。',
        }
      case 'not_found':
        return {
          title: '记录不存在',
          detail: '该记录可能已被删除，或链接里的标识不正确。请返回列表后重新打开。',
        }
      case 'conflict':
        return {
          title: '与现有记录冲突',
          detail: error.message?.trim() || '服务端拒绝了这次修改，请刷新后核对当前值再提交。',
        }
      case 'invalid':
        return {
          title: '提交的内容不完整或不合法',
          detail: error.message?.trim() || '请检查必填项、稳定键格式和分类关系后重试。',
        }
      case 'too_large':
        return {
          title: '提交的内容超过大小上限',
          detail:
            error.message?.trim() ||
            '请求体或图片超过服务端允许的大小。请压缩图片或缩短内容后重试。',
        }
      case 'unsupported_media':
        return {
          title: '不支持的图片格式',
          detail: error.message?.trim() || '服务端只接受 PNG 或 JPEG 图片，请重新选择本机文件。',
        }
      case 'invalid_response':
        return {
          title: '后端返回的内容不符合约定',
          detail: '目录接口的响应格式与管理端预期不一致。请确认管理端与后端版本匹配。',
        }
      case 'timeout':
        return {
          title: '后端响应超时',
          detail: '目录接口在限定时间内没有响应。请确认后端服务运行正常后重试。',
        }
      case 'network':
        return {
          title: '无法连接后端',
          detail: '请求没有到达后端服务。请确认后端已启动、网络与网关可达后重试。',
        }
      case 'failed':
        return {
          title: '后端返回了错误',
          detail:
            error.status === undefined
              ? error.message?.trim() || '服务端未能完成这次请求，请稍后重试。'
              : `服务端返回 HTTP ${error.status}。请稍后重试；持续出现时请联系运维。`,
        }
      case 'cancelled':
        return { title: '请求已取消', detail: '上一次请求被新的操作取代。' }
    }
  }
  return {
    title: '请求失败',
    detail: '未能完成这次请求。请稍后重试。',
  }
}

/** 401、403 与取消之外的可重试错误；会话失效或无权限时重复请求没有意义。 */
export function isRetryable(error: unknown): boolean {
  if (!(error instanceof CatalogApiError)) return true
  return (
    error.kind !== 'unauthorized' &&
    error.kind !== 'forbidden' &&
    error.kind !== 'cancelled' &&
    error.kind !== 'too_large' &&
    error.kind !== 'unsupported_media'
  )
}

/**
 * 写操作结果未知：服务不可用、网络中断、超时、5xx 或回执与请求对不上。
 * 这些情况下不能宣称上一次保存成功，也不能直接重发；必须先重新读取当前资料。
 */
export function isUnknownSaveResult(error: unknown): boolean {
  if (!(error instanceof CatalogApiError)) return true
  return (
    error.kind === 'network' ||
    error.kind === 'timeout' ||
    error.kind === 'failed' ||
    error.kind === 'invalid_response'
  )
}
