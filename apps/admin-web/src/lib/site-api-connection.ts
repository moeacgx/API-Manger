// 站点 API 连接的面向上游文案与本地校验（#172）。
//
// 这里只做两件事：
// - 把合同里的方式、账号字段和平台映射成管理员看得懂的名称；
// - 把错误 kind 映射成固定文案，并把草稿的必填项在本地先检查一遍。
// 错误说明永远不拼接服务端原文、地址、账号或凭据。

import {
  SiteConnectionApiError,
  connectionCredentialProblem,
  normalizeConnectionAddress,
  trimConnectionWhitespace,
  type AccountField,
  type ConnectionMethod,
  type ConnectionPlatform,
  type SiteConnectionErrorKind,
  type SiteConnectionMethod,
} from '@/api/site-api-connection'

export const METHOD_LABELS: Record<ConnectionMethod, string> = {
  account: '账号登录',
  authorized: '已授权的访问令牌',
  key: 'API Key（仅模型调用）',
}

export const ACCOUNT_FIELD_LABELS: Record<AccountField, string> = {
  username: '账号',
  user_id: '用户 ID',
}

export const PLATFORM_LABELS: Record<ConnectionPlatform, string> = {
  sub2api: 'Sub2API',
  new_api: 'New API',
  openai_compatible: 'OpenAI 兼容',
}

export function methodLabel(method: ConnectionMethod | null): string {
  return method === null ? '未选择接入方式' : METHOD_LABELS[method]
}

export function accountFieldLabel(field: AccountField): string {
  return ACCOUNT_FIELD_LABELS[field]
}

/** 凭据输入框的标题：账号登录要密码，令牌与 Key 各自直达。 */
export function credentialLabel(method: ConnectionMethod | null): string {
  switch (method) {
    case 'account':
      return '密码'
    case 'authorized':
      return '访问令牌'
    case 'key':
      return 'API Key'
    default:
      return '凭据'
  }
}

/** 只对管理员解释方式的能力边界；不改变服务端允许集。 */
export function methodNote(method: ConnectionMethod | null): string | null {
  return method === 'key' ? 'API Key 只读取模型列表，仅用于模型调用，不能代表管理授权。' : null
}

export function platformLabel(platform: ConnectionPlatform): string {
  return PLATFORM_LABELS[platform]
}

export function findConnectionMethod(
  methods: SiteConnectionMethod[],
  kind: ConnectionMethod,
): SiteConnectionMethod | null {
  return methods.find((method) => method.kind === kind) ?? null
}

/** 所选方式是否需要账号/用户 ID；不需要时草稿里的 account 必须是 null。 */
export function accountFieldFor(
  methods: SiteConnectionMethod[],
  method: ConnectionMethod | null,
): AccountField | null {
  if (method === null) return null
  return findConnectionMethod(methods, method)?.account_field ?? null
}

export interface ConnectionDraftInput {
  api_base_url: string
  method: ConnectionMethod | null
  account: string
  secret: string
}

/**
 * 返回第一个阻止测试/保存的原因；全部合格时返回 null。
 * 顺序固定：地址 → 方式 → 账号 → 凭据，让管理员先处理最前面的问题。
 */
export function connectionDraftProblem(
  input: ConnectionDraftInput,
  methods: SiteConnectionMethod[],
): string | null {
  const address = normalizeConnectionAddress(input.api_base_url)
  if (!address.ok) return address.message

  if (input.method === null) return '请选择接入方式。'
  const method = findConnectionMethod(methods, input.method)
  if (!method) return '所选接入方式不在这个站点支持的范围内，请重新选择。'

  if (method.account_field !== null && trimConnectionWhitespace(input.account) === '') {
    return `请填写${accountFieldLabel(method.account_field)}。`
  }
  if (trimConnectionWhitespace(input.secret) === '') {
    return `请填写${credentialLabel(input.method)}。`
  }
  return connectionCredentialProblem(input.method, method.account_field === null ? null : input.account, input.secret)
}

export interface ConnectionNotice {
  variant: 'default' | 'warning' | 'destructive'
  title: string
  detail: string
}

interface NoticeCopy {
  variant: ConnectionNotice['variant']
  title: string
  detail: string
}

const ERROR_COPY: Record<SiteConnectionErrorKind, NoticeCopy> = {
  invalid_input: {
    variant: 'destructive',
    title: '提交的内容不合格',
    detail:
      'API 地址必须是完整的 HTTPS 地址，接入方式必须属于这个站点支持的范围。请修改后重新测试。',
  },
  unauthorized: {
    variant: 'destructive',
    title: '登录已失效',
    detail: '服务端不再认可当前会话。请重新登录后再试。',
  },
  forbidden: {
    variant: 'destructive',
    title: '没有配置这个连接的权限',
    detail:
      '会话仍然有效，但服务端没有授予写入权限。凭据与测试证明已清除；调整授权后重新读取。',
  },
  not_found: {
    variant: 'destructive',
    title: '站点不存在',
    detail: '该站点可能已被删除，或标识不正确。请返回列表后重新打开。',
  },
  version_conflict: {
    variant: 'destructive',
    title: '连接已被更新',
    detail:
      '这份草稿基于旧版本，没有保存；旧连接保持不变。请重新读取当前连接后再决定。',
  },
  test_required: {
    variant: 'warning',
    title: '需要重新测试',
    detail: '测试证明已过期，或草稿与测试时的内容不一致。请重新测试连接后再保存。',
  },
  upstream_verification_required: {
    variant: 'warning',
    title: '上游登录验证未通过',
    detail: '当前连接不受影响；可手动选择该站点支持的接入方式。',
  },
  credential_rejected: {
    variant: 'destructive',
    title: '凭据被上游拒绝',
    detail: '上游拒绝了这个账号或凭据。当前连接不受影响；请核对后重试。',
  },
  connection_unverified: {
    variant: 'warning',
    title: '无法确认连接',
    detail: '上游没有给出可用的验证结果。当前连接不受影响；请稍后重测。',
  },
  connection_unavailable: {
    variant: 'warning',
    title: '此站点尚未开放 API 连接配置',
    detail: '部署没有为这个站点登记连接能力。测试与保存都已关闭；已有配置不会被删除。',
  },
  network: {
    variant: 'destructive',
    title: '无法连接后端',
    detail: '请求没有到达后端服务。请确认后端已启动、网络可达后重试。',
  },
  timeout: {
    variant: 'warning',
    title: '后端响应超时',
    detail: '连接接口在限定时间内没有响应，结果未知。请重新读取核对；不会自动重发保存。',
  },
  cancelled: {
    variant: 'default',
    title: '请求已取消',
    detail: '上一次请求被新的操作取代。',
  },
  invalid_response: {
    variant: 'destructive',
    title: '后端返回的内容不符合约定',
    detail: '连接接口的响应格式与管理端预期不一致。请确认管理端与后端版本匹配。',
  },
  failed: {
    variant: 'destructive',
    title: '后端返回了错误',
    detail: '服务端未能完成这次请求，请稍后重试。',
  },
}

/**
 * 只按固定 kind 取文案。不是合同错误的对象一律给通用说明，
 * 消息里不带原始错误，避免把服务端或上游原文带进界面。
 */
export function describeConnectionError(error: unknown): ConnectionNotice {
  if (error instanceof SiteConnectionApiError) {
    const copy = ERROR_COPY[error.kind]
    if (copy) return { ...copy }
  }
  return {
    variant: 'destructive',
    title: '请求失败',
    detail: '未能完成这次请求。请稍后重试。',
  }
}

/** 写操作结果未知：只重新读取核对，不自动重发写入。 */
export function isUnknownConnectionResult(error: unknown): boolean {
  if (!(error instanceof SiteConnectionApiError)) return true
  return (
    error.kind === 'network' ||
    error.kind === 'timeout' ||
    error.kind === 'failed' ||
    error.kind === 'invalid_response'
  )
}
