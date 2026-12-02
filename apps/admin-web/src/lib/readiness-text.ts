import type { UnavailableReason } from '@/composables/useReadiness'

export interface UnavailableCopy {
  title: string
  detail: string
}

// 不可用原因 → 面向管理员的说明。只描述现象和下一步，不展示后端返回的任何原文。
export function describeUnavailable(reason: UnavailableReason, httpStatus?: number): UnavailableCopy {
  switch (reason) {
    case 'not_ready':
      return {
        title: '后端已响应，但尚未就绪',
        detail: '后端进程在运行，但依赖服务（例如数据库）暂不可用。请稍后重试；持续出现时请联系运维。',
      }
    case 'timeout':
      return {
        title: '后端响应超时',
        detail: '就绪接口在限定时间内没有响应。请确认后端服务与网关运行正常后重试。',
      }
    case 'network':
      return {
        title: '无法连接后端',
        detail: '请求没有到达后端服务。请确认后端已启动、网络与网关可达后重试。',
      }
    case 'invalid_response':
      return {
        title: '后端返回的内容不符合约定',
        detail: '就绪接口的响应格式与管理端预期不一致。请确认管理端与后端版本匹配。',
      }
    case 'unexpected_status':
      return {
        title: '后端返回了意外的状态码',
        detail:
          httpStatus === undefined
            ? '就绪接口约定只返回 200 或 503，本次返回了其他状态。'
            : `就绪接口约定只返回 200 或 503，本次返回了 HTTP ${httpStatus}。`,
      }
  }
}
