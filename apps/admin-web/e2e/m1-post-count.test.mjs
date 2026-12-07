// 离线反例：入队 POST 计数必须贯穿整个场景，期间同键第三次 POST 必须让收尾断言失败。
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { assertEnqueuePostCount } from './m1-post-count.mjs'

const ENQUEUE = '/api/v1/intake/rules/r1/enqueue'

test('正常对照：整场景恰好两次入队，逐阶段与收尾断言均通过', () => {
  const posts = []
  posts.push(ENQUEUE) // 首轮确认入队
  assertEnqueuePostCount(posts, 1, '首轮入队受理')
  posts.push(ENQUEUE) // 发起新的复核，同一规则路径
  assertEnqueuePostCount(posts, 2, '新键入队受理')
  assertEnqueuePostCount(posts, 2, '场景收尾')
})

test('盲区反例：重开早期计数为 2，之后同键第三次 POST 必须让收尾断言失败', () => {
  const posts = []
  posts.push(ENQUEUE)
  posts.push(ENQUEUE)
  // 早期检查通过：这正是只看重开前后、启不到收尾的盲区。
  assertEnqueuePostCount(posts, 2, '重开后')
  // 异步同键重试在重开读取之后才到达；按唯一请求键去重会把这次吞掉。
  posts.push(ENQUEUE)
  assert.throws(
    () => assertEnqueuePostCount(posts, 2, '场景收尾'),
    (error) => {
      assert.match(error.message, /场景收尾/)
      assert.match(error.message, /应恰好 2 次/)
      assert.match(error.message, /实际 3 次/)
      return true
    },
  )
})

test('负面对照：意外提前多出的 POST 在阶段检查点即失败', () => {
  const posts = [ENQUEUE, ENQUEUE]
  assert.throws(() => assertEnqueuePostCount(posts, 1, '首轮入队受理'), /首轮入队受理/)
})
