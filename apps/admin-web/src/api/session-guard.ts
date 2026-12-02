// 受保护请求与会话之间的“代际”开关。
//
// 每个已登录会话对应一个代际（epoch）。受保护请求在发出时记下当时的代际：
// - 401：只有代际仍是当前的请求才会让会话失效；退出或重新登录之后才返回的旧 401
//   不会把新会话踢下线。
// - 代际一旦结束（401、退出、新登录），该代际所有在途请求都会被取消，
//   晚到的响应也会被丢弃，不会写进新会话的界面。
// 这里只保存一个数字和一个取消信号，不保存 cookie、身份或任何请求内容。

type UnauthorizedListener = () => void

let epoch = 0
let controller = new AbortController()
const listeners = new Set<UnauthorizedListener>()

export function sessionEpoch(): number {
  return epoch
}

/** 当前代际的取消信号：代际结束时触发。 */
export function sessionSignal(): AbortSignal {
  return controller.signal
}

/** 结束当前代际并取消其在途请求，返回新的代际。登录成功、退出、401 都调用它。 */
export function rotateSessionEpoch(): number {
  controller.abort()
  controller = new AbortController()
  epoch += 1
  return epoch
}

/** 受保护请求收到 401：仅当它属于当前代际时才结束该代际（取消其余在途请求）并通知会话层。 */
export function reportUnauthorized(startedIn: number): boolean {
  if (startedIn !== epoch) return false
  rotateSessionEpoch()
  for (const listener of [...listeners]) listener()
  return true
}

export function onSessionUnauthorized(listener: UnauthorizedListener): () => void {
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
  }
}
