import { CatalogApiError } from '@/api/catalog'

export interface CatalogErrorCopy {
  title: string
  detail: string
}

// 错误说明面向管理员：说明发生了什么、下一步做什么。
// 只使用契约里的 error.message；令牌、驱动信息和请求原文一律不进入界面。
export function describeCatalogError(error: unknown): CatalogErrorCopy {
  if (error instanceof CatalogApiError) {
    switch (error.kind) {
      case 'unauthorized':
        return {
          title: '需要有效的管理员访问令牌',
          detail: '目录接口要求管理员访问令牌。请在上方输入当前部署配置的令牌后再试；令牌只保存在本页内存。',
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

/** 401 之外的可重试错误；令牌无效需要先更新令牌，不提供无意义的重复请求。 */
export function isRetryable(error: unknown): boolean {
  if (!(error instanceof CatalogApiError)) return true
  return error.kind !== 'unauthorized' && error.kind !== 'cancelled'
}
