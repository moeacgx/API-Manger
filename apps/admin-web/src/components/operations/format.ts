import { OperationsApiError } from '@/api/operations'

// 运营首页的展示文案：只描述现象和下一步，不回显服务端原文。
// 倍率是服务端十进制字符串，原样显示，不转浮点；null 表示没有可声明的值，不写成 0。

export interface ErrorCopy {
  title: string
  detail: string
  retryable: boolean
}

export function describeOperationsError(error: unknown): ErrorCopy {
  if (error instanceof OperationsApiError) {
    switch (error.kind) {
      case 'unauthorized':
        return {
          title: '登录已失效',
          detail: '服务端不再认可当前会话；页面上的运营数据已清除。请重新登录后再试。',
          retryable: false,
        }
      case 'forbidden':
        return {
          title: '没有读取权限',
          detail: '会话仍然有效，但服务端拒绝了这次读取（目录读取权限不足或来源不被接受）。已清除之前的数据。',
          retryable: false,
        }
      case 'invalid':
        return {
          title: '请求参数不被接受',
          detail: '用途或模型键不符合服务端规则，请重新读取范围列表后再选择。',
          retryable: false,
        }
      case 'unavailable':
        return {
          title: '服务暂时不可用',
          detail: '服务端或数据库暂时无法完成这次读取（含锁等待超时）。可以稍后重试。',
          retryable: true,
        }
      case 'invalid_response':
        return {
          title: '后端返回格式与约定不符',
          detail: '响应没有通过范围与口径校验，已拒绝显示。请确认管理端与后端版本匹配。',
          retryable: false,
        }
      case 'timeout':
        return { title: '后端响应超时', detail: '读取在限定时间内没有响应，可以稍后重试。', retryable: true }
      case 'network':
        return {
          title: '无法连接后端',
          detail: '请求没有到达后端服务。请确认网络与网关可达后重试。',
          retryable: true,
        }
      case 'cancelled':
        return { title: '读取已中断', detail: '上一次读取被新的选择或页面切换取代，没有写入界面。', retryable: true }
      case 'failed':
        return {
          title: '后端返回了错误',
          detail: error.status === undefined ? '服务端未能完成这次读取。' : `服务端返回 HTTP ${error.status}，可以稍后重试。`,
          retryable: true,
        }
    }
  }
  return { title: '读取失败', detail: '未能完成这次读取，请稍后重试。', retryable: true }
}

const instantFormatter = new Intl.DateTimeFormat('zh-CN', { dateStyle: 'medium', timeStyle: 'medium' })

export function formatInstant(value: string): string {
  const date = new Date(value)
  return Number.isNaN(date.getTime()) ? '未记录' : instantFormatter.format(date)
}

export function formatMultiplier(value: string): string {
  return `${value}×`
}

export function pendingReasonCopy(reason: string | null): string | null {
  if (reason === null) return null
  if (reason === 'stale_ineligible_or_unresolved_omitted') {
    return '部分任务已过期、不再合格、已被决定或无法核对，已被省略；省略数量不代表待办减少。'
  }
  if (reason === 'preflight_rule_scope_exceeds_bound') {
    return '规则范围超过预检上限，这次没有扫描任何任务；不能据此认为没有待办。'
  }
  return '服务端给出了未识别的原因，已按“不确定”处理。'
}
