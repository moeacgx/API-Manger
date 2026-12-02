import { IntakeApiError } from '@/api/intake'

export interface IntakeErrorCopy {
  title: string
  detail: string
}

// 错误说明面向管理员：发生了什么、下一步做什么。
// 只使用契约里的 error.message；令牌、驱动信息和请求原文一律不进入界面。
export function describeIntakeError(error: unknown): IntakeErrorCopy {
  if (error instanceof IntakeApiError) {
    switch (error.kind) {
      case 'unauthorized':
        return {
          title: '需要有效的管理员访问令牌',
          detail: '入库接口的读写都需要管理员访问令牌。请在上方输入当前部署配置的令牌后再试；令牌只保存在本页内存。',
        }
      case 'forbidden':
        return {
          title: '没有执行这个操作的权限',
          detail: error.message?.trim() || '当前管理员身份不能执行这次操作。请确认部署配置后再试。',
        }
      case 'not_found':
        return {
          title: '规则或任务不存在',
          detail: '该记录可能已删除，或链接里的标识不正确。请刷新列表后重新打开。',
        }
      case 'conflict':
        return {
          title: '规则版本已变化',
          detail:
            error.message?.trim() ||
            '服务端保存的规则版本与当前页面不一致，未覆盖任何内容。请刷新规则后核对再提交。',
        }
      case 'invalid':
        return {
          title: '提交的内容不合法',
          detail: error.message?.trim() || '请检查名称、标签、倍率上限和测试方案后重试。新建规则必须停用。',
        }
      case 'invalid_query':
        return {
          title: '筛选条件不被接受',
          detail: error.message?.trim() || '队列筛选只支持规则、站点、状态、来源与分页。请清除筛选后重试。',
        }
      case 'invalid_response':
        return {
          title: '后端返回的内容不符合约定',
          detail: '入库接口的响应格式与管理端预期不一致。请确认管理端与后端版本匹配。',
        }
      case 'timeout':
        return {
          title: '后端响应超时',
          detail: '入库接口在限定时间内没有响应。请确认后端服务运行正常后重试。',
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
  return { title: '请求失败', detail: '未能完成这次请求。请稍后重试。' }
}

/** 401 与取消之外的可重试错误；令牌无效需要先更新令牌，不提供无意义的重复请求。 */
export function isIntakeRetryable(error: unknown): boolean {
  if (!(error instanceof IntakeApiError)) return true
  return error.kind !== 'unauthorized' && error.kind !== 'cancelled'
}
