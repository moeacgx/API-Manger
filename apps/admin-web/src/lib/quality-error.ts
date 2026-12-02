import { QualityApiError } from '@/api/quality'

export interface QualityErrorCopy {
  title: string
  detail: string
}

// 错误说明面向管理员：发生了什么、下一步做什么。
// 只使用契约里的 error.message；凭据、驱动信息和请求原文一律不进入界面。

export function describeQualityError(error: unknown): QualityErrorCopy {
  if (error instanceof QualityApiError) {
    switch (error.kind) {
      case 'unauthorized':
        return {
          title: '登录已失效',
          detail: '服务端不再认可当前会话。请重新登录后再试。',
        }
      case 'forbidden':
        return {
          title: '没有执行这个操作的权限',
          detail:
            '会话仍然有效，但服务端没有授予这个方案或实例的范围权限。请联系管理员调整授权后再试。',
        }
      case 'not_found':
        return {
          title: '方案或任务不存在',
          detail: '该记录可能已删除，或标识不正确。请刷新方案列表后重新打开。',
        }
      case 'conflict':
        return {
          title: '方案版本已变化',
          detail:
            error.message?.trim() ||
            '服务端保存的版本与当前页面不一致，未覆盖任何内容。请显式读取服务端版本后核对再提交。',
        }
      case 'invalid':
        return {
          title: '提交的内容不合法',
          detail:
            error.message?.trim() ||
            '请检查名称、线路、测项、轮次与预算后重试；服务端仍是最终判定。',
        }
      case 'unavailable':
        return {
          title: '质量服务暂不可用',
          detail: '服务端暂时无法完成这次请求，可以稍后重试；原操作键在重试时保持不变。',
        }
      case 'invalid_response':
        return {
          title: '后端返回的内容不符合约定',
          detail: '质量接口的响应格式与管理端预期不一致。请确认管理端与后端版本匹配。',
        }
      case 'timeout':
        return {
          title: '后端响应超时',
          detail: '质量接口在限定时间内没有响应。请求可能已经到达服务端，重放时请沿用原操作键。',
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
              : `服务端返回 HTTP ${error.status}。请求可能已经被受理；请按原操作键重放或重新读取回执。`,
        }
      case 'cancelled':
        return { title: '请求已取消', detail: '上一次请求被新的操作或会话变化取代。' }
    }
  }
  return { title: '请求失败', detail: '未能完成这次请求。请稍后重试。' }
}

/** 401、403 与取消之外的可重试错误；会话失效或无权限时重复请求没有意义。 */
export function isQualityRetryable(error: unknown): boolean {
  if (!(error instanceof QualityApiError)) return true
  return error.kind !== 'unauthorized' && error.kind !== 'forbidden' && error.kind !== 'cancelled'
}

/**
 * 执行请求的结果是否“未确认”：网络、超时、5xx、不可解析都可能是已受理。
 * 这类情况不换操作键，只按原键重放或读取回执。
 */
export function isExecutionUnconfirmed(error: unknown): boolean {
  if (!(error instanceof QualityApiError)) return true
  return !(
    error.kind === 'unauthorized' ||
    error.kind === 'forbidden' ||
    error.kind === 'not_found' ||
    error.kind === 'conflict' ||
    error.kind === 'invalid'
  )
}
