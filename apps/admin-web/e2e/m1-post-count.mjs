// 规则入队 POST 的精确计数断言：按到达次数计数，不按请求键去重；
// 同键重试也必须让期望次数显式加一，任何阶段检查点与场景收尾共用同一个计数。
export function assertEnqueuePostCount(posts, expected, phase) {
  if (posts.length !== expected) {
    throw new Error(`${phase}：规则入队 POST 应恰好 ${expected} 次，实际 ${posts.length} 次`)
  }
  return posts.length
}
