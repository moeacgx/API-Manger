// 折算倍率的精确十进制比较：不把倍率转成浮点数，也不引入依赖。
// 后端用 Rust Decimal（96 位尾数，小数位 ≤ 28），QuoteInput::evaluate 以 normalize().to_string() 输出，
// 所以合法值是无符号、无指数的十进制字符串：整数部分最多 29 位，小数部分最多 28 位。
// 超出这个范围、非正数或格式不对的值一律不可比，调用方把它们放在可比行之后。

export interface PositiveDecimal {
  /** 去掉前导零的整数部分；形如 0.x 的值为空串。 */
  int: string
  /** 去掉尾随零的小数部分；整数为空串。 */
  frac: string
}

const UNSIGNED_DECIMAL = /^([0-9]+)(?:\.([0-9]+))?$/

export const MAX_INTEGER_DIGITS = 29
export const MAX_FRACTION_DIGITS = 28

/** 只接受无符号十进制字符串；零、负数、带指数或超出后端 Decimal 范围的值返回 null。 */
export function parsePositiveDecimal(text: string): PositiveDecimal | null {
  const match = UNSIGNED_DECIMAL.exec(text)
  if (!match) return null
  const int = match[1]!.replace(/^0+/, '')
  const frac = (match[2] ?? '').replace(/0+$/, '')
  if (int.length > MAX_INTEGER_DIGITS || frac.length > MAX_FRACTION_DIGITS) return null
  if (!int && !frac) return null
  return { int, frac }
}

/** 精确比较两个正十进制：数值相同（如 0.20 与 0.2）返回 0，由调用方保留原相对顺序。 */
export function compareDecimal(a: PositiveDecimal, b: PositiveDecimal): number {
  if (a.int.length !== b.int.length) return a.int.length < b.int.length ? -1 : 1
  if (a.int !== b.int) return a.int < b.int ? -1 : 1
  if (a.frac === b.frac) return 0
  const width = Math.max(a.frac.length, b.frac.length)
  const left = a.frac.padEnd(width, '0')
  const right = b.frac.padEnd(width, '0')
  if (left === right) return 0
  return left < right ? -1 : 1
}
