import { shallowRef } from 'vue'
import { siteIconUrl } from '@/api/sources'

// 管理员保存站点图标后，列表、详情与收藏里的同源图标要立刻重新请求。
// 这里只保存每个站点的本地刷新次数，作为查询串附加到既有图标地址：
// 地址仍然是同一个服务端接口，不引入外站、不猜图标内容。
// 计数只活在当前会话的内存里；退出并重新登录后自然归零。

const revisions = shallowRef<Record<string, number>>({})

export function siteIconRevision(siteId: string): number {
  return revisions.value[siteId] ?? 0
}

/** 列表、详情与收藏共用这个地址；没有保存过图标时与既有地址完全相同。 */
export function siteIconSrc(siteId: string): string {
  const base = siteIconUrl(siteId)
  const revision = siteIconRevision(siteId)
  return revision > 0 ? `${base}?v=${revision}` : base
}

/** 保存成功后调用：只影响这个站点的图标，其它站点保持原地址。 */
export function bumpSiteIcon(siteId: string): void {
  revisions.value = { ...revisions.value, [siteId]: siteIconRevision(siteId) + 1 }
}

/** 测试用：清空本地刷新计数，避免用例之间互相影响。 */
export function resetSiteIconRevisions(): void {
  revisions.value = {}
}
