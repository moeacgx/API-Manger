import { describe, expect, it } from 'vitest'
import { SiteConnectionApiError } from '@/api/site-api-connection'
import {
  accountFieldLabel,
  connectionDraftProblem,
  credentialLabel,
  describeConnectionError,
  methodLabel,
  platformLabel,
} from './site-api-connection'

// 站点连接的面向上游文案与本地校验：只使用固定文案，凭据与地址不进入错误说明。

const methods = [
  { kind: 'account' as const, account_field: 'username' as const },
  { kind: 'key' as const, account_field: null },
]

const draft = {
  api_base_url: 'https://api.example.org',
  method: 'account' as const,
  account: 'admin',
  secret: 'synthetic-secret',
}

describe('站点连接文案：方式与字段名称', () => {
  it('方式名称按服务端允许集展示', () => {
    expect(methodLabel('account')).toBe('账号登录')
    expect(methodLabel('authorized')).toBe('已授权的访问令牌')
    expect(methodLabel('key')).toBe('API Key（仅模型调用）')
    expect(methodLabel(null)).toBe('未选择接入方式')
  })

  it('账号字段与凭据名称随方式变化', () => {
    expect(accountFieldLabel('username')).toBe('账号')
    expect(accountFieldLabel('user_id')).toBe('用户 ID')
    expect(credentialLabel('account')).toBe('密码')
    expect(credentialLabel('authorized')).toBe('访问令牌')
    expect(credentialLabel('key')).toBe('API Key')
    expect(credentialLabel(null)).toBe('凭据')
  })

  it('平台名称只映射合同里的三值', () => {
    expect(platformLabel('sub2api')).toBe('Sub2API')
    expect(platformLabel('new_api')).toBe('New API')
    expect(platformLabel('openai_compatible')).toBe('OpenAI 兼容')
  })
})

describe('站点连接文案：草稿本地校验', () => {
  it.each([
    { secret: '密'.repeat(683) }, { account: '账'.repeat(85) },
    { account: ' admin' }, { secret: 'x\ny' },
    { method: 'key' as const, secret: 'key with space' },
  ])('界面校验同步阻止不合后端合同的输入：%o', (patch) => {
    expect(connectionDraftProblem({ ...draft, ...patch }, methods)).not.toBeNull()
  })

  it('用户 ID 校验标准正 i64 十进制且允许最大值', () => {
    const allowed = [{ kind: 'authorized' as const, account_field: 'user_id' as const }]
    for (const account of ['0', '01', '+1', '-1', '1.0', '9223372036854775808']) {
      expect(connectionDraftProblem({ ...draft, method: 'authorized', account }, allowed)).not.toBeNull()
    }
    expect(connectionDraftProblem({ ...draft, method: 'authorized', account: '9223372036854775807' }, allowed)).toBeNull()
  })
  it('合格草稿返回 null', () => {
    expect(connectionDraftProblem(draft, methods)).toBeNull()
  })

  it('地址必须是不含账号、查询与片段的 HTTPS 地址', () => {
    expect(connectionDraftProblem({ ...draft, api_base_url: '' }, methods)).toBe('请填写 API 地址。')
    expect(connectionDraftProblem({ ...draft, api_base_url: 'http://a' }, methods)).toContain(
      'https://',
    )
    expect(
      connectionDraftProblem({ ...draft, api_base_url: 'https://user:pass@a' }, methods),
    ).toContain('用户名或密码')
    expect(connectionDraftProblem({ ...draft, api_base_url: 'https://a/?x=1' }, methods)).toContain(
      '查询参数',
    )
  })

  it('方式必须是服务端登记过的', () => {
    expect(connectionDraftProblem({ ...draft, method: null }, methods)).toBe('请选择接入方式。')
    expect(connectionDraftProblem(draft, [{ kind: 'key', account_field: null }])).toBe(
      '所选接入方式不在这个站点支持的范围内，请重新选择。',
    )
  })

  it('账号与凭据按所选方式要求填写', () => {
    expect(connectionDraftProblem({ ...draft, account: '  ' }, methods)).toBe('请填写账号。')
    expect(
      connectionDraftProblem({ ...draft, secret: ' ' }, methods),
    ).toBe('请填写密码。')
    expect(
      connectionDraftProblem({ ...draft, method: 'key', account: '', secret: '' }, methods),
    ).toBe('请填写API Key。')
    expect(
      connectionDraftProblem(
        { ...draft, method: 'key', account: '', secret: '' },
        [{ kind: 'key', account_field: null }],
      ),
    ).toBe('请填写API Key。')
  })

  it('U+FEFF 与 Rust 的 trim 规则一致：单独出现时不是空白', () => {
    expect(connectionDraftProblem({ ...draft, account: '\uFEFF', secret: '\uFEFF' }, methods)).toBeNull()
  })

  it('用户 ID 方式的账号提示使用对应名称', () => {
    expect(
      connectionDraftProblem({ ...draft, account: '' }, [{ kind: 'account', account_field: 'user_id' }]),
    ).toBe('请填写用户 ID。')
  })
})

describe('站点连接文案：错误说明', () => {
  it('上游登录验证失败使用合同规定的固定文案', () => {
    const copy = describeConnectionError(
      new SiteConnectionApiError('upstream_verification_required', 422),
    )
    expect(copy.variant).toBe('warning')
    expect(`${copy.title}。${copy.detail}`).toContain(
      '上游登录验证未通过。当前连接不受影响；可手动选择该站点支持的接入方式。',
    )
  })

  it('凭据拒绝、连接不可验证与配置变更分别给出不同说明', () => {
    const titles = (
      ['credential_rejected', 'connection_unverified', 'version_conflict', 'test_required'] as const
    ).map((kind) => describeConnectionError(new SiteConnectionApiError(kind)).title)
    expect(new Set(titles).size).toBe(4)
  })

  it('未开放与结果未知分别处理', () => {
    expect(describeConnectionError(new SiteConnectionApiError('connection_unavailable')).title).toBe(
      '此站点尚未开放 API 连接配置',
    )
    expect(describeConnectionError(new SiteConnectionApiError('timeout')).detail).toContain(
      '结果未知',
    )
    expect(describeConnectionError(new SiteConnectionApiError('invalid_response')).title).toBe(
      '后端返回的内容不符合约定',
    )
  })

  it('未知错误只给通用说明，不回显任何输入', () => {
    const copy = describeConnectionError(new Error('synthetic-secret at https://api.example.org'))
    const text = JSON.stringify(copy)
    expect(text).not.toContain('synthetic-secret')
    expect(text).not.toContain('api.example.org')
    expect(copy.title).toBe('请求失败')
  })

  it('每种合同错误都有标题与说明，且不包含凭据词', () => {
    const kinds = [
      'invalid_input',
      'unauthorized',
      'forbidden',
      'not_found',
      'version_conflict',
      'test_required',
      'upstream_verification_required',
      'credential_rejected',
      'connection_unverified',
      'connection_unavailable',
      'network',
      'timeout',
      'cancelled',
      'invalid_response',
      'failed',
    ] as const
    for (const kind of kinds) {
      const copy = describeConnectionError(new SiteConnectionApiError(kind))
      expect(copy.title).not.toBe('')
      expect(copy.detail).not.toBe('')
      expect(copy.detail).not.toContain('synthetic-secret')
    }
  })
})
