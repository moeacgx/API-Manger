import {
  AccessApiError,
  type CredentialPurpose,
  type CredentialSlotStatus,
  type CredentialWriteStatus,
  type SetupPermission,
} from '@/api/access'

// 设置页的固定文案。错误说明只由错误分类决定：不回显服务端正文、密码、候选或数据库异常，
// 也不区分账号是否存在。

export interface AccessCopy {
  title: string
  detail: string
}

const RECHECK = '请先重新读取当前状态，核对后再明确提交；页面不会自动用新版本重试。'

export function describeAccessError(error: unknown): AccessCopy {
  if (!(error instanceof AccessApiError)) {
    return { title: '请求失败', detail: `未能完成这次请求。${RECHECK}` }
  }
  switch (error.kind) {
    case 'unauthorized':
      return { title: '登录已失效', detail: '服务端不再认可当前会话。请重新登录后再试。' }
    case 'forbidden':
      return {
        title: '没有执行这个操作的权限',
        detail: '会话仍然有效，但服务端没有授予这次操作所需的角色或授权。请联系安装管理员调整后再试。',
      }
    case 'invalid_request':
      return { title: '提交的内容不被接受', detail: '请检查各项填写和选择是否完整、长度是否符合要求后再提交。' }
    case 'stale_version':
    case 'conflict':
      return {
        title: '数据已被更新，这次修改没有生效',
        detail: `服务端保存的版本与页面上的不一致，未覆盖任何内容。${RECHECK}`,
      }
    case 'last_administrator':
      return {
        title: '不能这样修改：必须保留一位安装管理员',
        detail: '系统至少要保留一位启用且有登录密码的安装管理员。请先让另一位管理员就绪，再修改这一位。',
      }
    case 'rejected':
      return { title: '候选没有通过验证', detail: '服务端拒绝了这次提交的内容，已有凭据没有改变。请重新输入后再试。' }
    case 'rate_limited':
      return { title: '操作太频繁，请稍后再试', detail: '服务端暂时限制了请求频率。请稍等片刻后重新读取状态。' }
    case 'unproven':
      return {
        title: '验证器未启用，不能录入或轮换',
        detail: '服务端还没有为这个用途登记受信验证器。已有引用仍可撤销。',
      }
    case 'unavailable':
      return { title: '服务暂时不可用', detail: `这次修改可能已经生效，也可能没有。${RECHECK}` }
    case 'timed_out':
    case 'timeout':
      return { title: '服务端响应超时', detail: `这次修改可能已经生效，也可能没有。${RECHECK}` }
    case 'network':
      return { title: '无法连接后端', detail: `请求可能没有到达后端，也可能已经被处理。${RECHECK}` }
    case 'invalid_response':
      return { title: '后端返回的内容不符合约定', detail: `这次修改的结果不确定。${RECHECK}` }
    case 'failed':
      return {
        title: '后端返回了错误',
        detail:
          error.status === undefined
            ? `服务端未能完成这次请求。${RECHECK}`
            : `服务端返回 HTTP ${error.status}。${RECHECK}`,
      }
    case 'cancelled':
      return { title: '请求已取消', detail: '上一次请求被新的操作取代或页面已离开。' }
  }
}

const ROLE_LABELS: Record<string, string> = {
  administrator: '安装管理员',
  reader: '只读',
  configurator: '配置',
  approver: '审批',
}

export function describeSetupRole(role: string): string {
  return ROLE_LABELS[role] ?? '未知角色'
}

const PERMISSION_LABELS: Record<SetupPermission, string> = {
  read: '读取',
  configure: '配置',
  approve_bind: '审批绑定',
}

export function describePermission(permission: SetupPermission): string {
  return PERMISSION_LABELS[permission]
}

const PURPOSE_LABELS: Record<CredentialPurpose, string> = {
  upstream_admin: '上游管理',
  model_test: '模型测试',
  downstream_admin: '下游管理',
}

export function describePurpose(purpose: CredentialPurpose): string {
  return PURPOSE_LABELS[purpose]
}

const SLOT_LABELS: Record<CredentialSlotStatus, string> = {
  empty: '待配置',
  present: '已存在',
  revoked: '已撤销',
}

export function describeSlotStatus(status: CredentialSlotStatus): string {
  return SLOT_LABELS[status]
}

export function describeWriteStatus(status: CredentialWriteStatus): string {
  return status === 'enabled' ? '验证器已启用' : '验证器未启用'
}

/** 实例同名时靠服务端稳定键与对象 ID 辨认；名称只是显示文案，不当身份。 */
export function instanceLabel(instance: {
  id: number
  display_name: string
  stable_key: string | null
}): string {
  const key = instance.stable_key ?? '未映射稳定键'
  return `${instance.display_name}（ID ${instance.id} · ${key}）`
}
