import type { AuthFailure, LogoutFailure } from '@/api/auth'
import type { LoginErrorReason } from '@/composables/useSession'

export interface AuthCopy {
  title: string
  detail: string
}

// 说明只描述现象和下一步：不展示服务端返回的原文，也不区分账号是否存在。

export function describeLoginError(reason: LoginErrorReason, retryAfterSeconds?: number): AuthCopy {
  switch (reason) {
    case 'credentials':
      return {
        title: '账号或密码不正确',
        detail: '请核对后重新输入。为安全起见，密码框已清空。',
      }
    case 'rate_limited':
      return {
        title: '尝试次数过多，暂时不能登录',
        detail:
          retryAfterSeconds === undefined
            ? '登录请求被限流，请稍后再试。'
            : `登录请求被限流，请约 ${retryAfterSeconds} 秒后再试。`,
      }
    case 'unavailable':
      return {
        title: '服务暂时不可用',
        detail: '后端暂时无法处理登录请求。请稍后重试；持续出现时请联系运维。',
      }
    case 'network':
      return {
        title: '无法连接后端',
        detail: '登录请求没有到达后端服务。请确认网络与网关可达后重试。',
      }
    case 'timeout':
      return {
        title: '后端响应超时',
        detail: '登录请求在限定时间内没有得到响应。请稍后重试。',
      }
    case 'forbidden':
      return {
        title: '登录请求被拒绝',
        detail: '服务端不接受这次请求的来源。请使用管理员提供的正式地址打开管理端后再试。',
      }
    case 'invalid_request':
      return {
        title: '登录信息格式不被接受',
        detail: '请检查账号与密码的长度后重试。',
      }
    case 'session_not_established':
      return {
        title: '登录未生效',
        detail: '服务端接受了登录，但读取不到会话。请确认使用正式地址访问，且浏览器允许保存 Cookie 后重试。',
      }
    case 'unexpected':
      return {
        title: '登录失败',
        detail: '服务端返回了意外的响应。请稍后重试；持续出现时请联系运维。',
      }
  }
}

export function describeSessionUnavailable(reason: AuthFailure | 'invalid_response'): AuthCopy {
  switch (reason) {
    case 'unavailable':
      return {
        title: '服务暂时不可用，无法确认登录状态',
        detail: '后端暂时无法查询会话。页面不会在确认身份前显示任何管理数据，请稍后重试。',
      }
    case 'network':
      return {
        title: '无法连接后端，无法确认登录状态',
        detail: '请求没有到达后端服务。请确认网络与网关可达后重试。',
      }
    case 'timeout':
      return {
        title: '后端响应超时，无法确认登录状态',
        detail: '会话查询在限定时间内没有响应。请稍后重试。',
      }
    case 'invalid_response':
      return {
        title: '后端返回的内容不符合约定',
        detail: '会话接口的响应格式与管理端预期不一致。请确认管理端与后端版本匹配。',
      }
    case 'unexpected':
      return {
        title: '后端返回了意外的响应，无法确认登录状态',
        detail: '请稍后重试；持续出现时请联系运维。',
      }
  }
}

export function describeLogoutUnconfirmed(reason: LogoutFailure): AuthCopy {
  const base = '本页的管理数据已清除，但服务端没有确认退出，这个会话可能仍然有效。'
  switch (reason) {
    case 'network':
      return { title: '服务端退出未确认', detail: `${base}请求没有到达后端，可以重试退出。` }
    case 'timeout':
      return { title: '服务端退出未确认', detail: `${base}后端响应超时，可以重试退出。` }
    case 'unavailable':
      return { title: '服务端退出未确认', detail: `${base}后端暂时不可用，可以稍后重试退出。` }
    case 'forbidden':
      return {
        title: '服务端退出未确认',
        detail: `${base}服务端拒绝了请求来源，请使用管理员提供的正式地址打开管理端后重试。`,
      }
    case 'unexpected':
      return { title: '服务端退出未确认', detail: `${base}服务端返回了意外的响应，可以重试退出。` }
  }
}

const ROLE_LABELS: Record<string, string> = {
  administrator: '管理员',
  reader: '只读',
  configurator: '配置',
  approver: '审批',
  agent: 'Agent',
}

/** 角色仅作展示：它来自服务端会话，但浏览器不会据此认可任何实例操作。 */
export function describeRole(role: string): string {
  return ROLE_LABELS[role] ?? '未知角色'
}
