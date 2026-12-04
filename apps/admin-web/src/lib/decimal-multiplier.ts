// 折算倍率的精确十进制比较：不把倍率转成浮点数，也不引入依赖。
// 后端用 Rust Decimal 1.43.0（96 位非负系数，上界 79228162514264337593543950335，小数位 ≤ 28），
// QuoteInput::evaluate 以 normalize().to_string() 输出，所以合法值是无符号、无指数的十进制字符串。
// 解析顺序：先确认实值是字符串（JSON 里的数字、数组或对象不会被正则隐式转换），
// 再按原始文本长度设上界（29 位整数 + 小数点 + 28 位小数 = 58 字符），
// 然后用原始完整字符串校验格式；能归一化的等价写法（如 0.20 与 0.2）只要不超长就仍被接受，
// 超过上界的只是不受限的补零输入，直接拒绝。归一化后要求非零、小数位 ≤ 28，
// 且系数不超过 96 位上界。超出范围、非正数或格式不对的值一律不可比，调用方把它们放在可比行之后。

export interface PositiveDecimal {
  /** 去掉前导零的整数部分；形如 0.x 的值为空串。 */
  int: string
  /** 去掉尾随零的小数部分；整数为空串。 */
  frac: string
}

const UNSIGNED_DECIMAL = /^([0-9]+)(?:\.([0-9]+))?$/

export const MAX_INTEGER_DIGITS = 29
export const MAX_FRACTION_DIGITS = 28
/** 原始文本长度上界：29 位整数 + 小数点 + 28 位小数；更长的输入视为不受限补零。 */
export const MAX_INPUT_LENGTH = MAX_INTEGER_DIGITS + 1 + MAX_FRACTION_DIGITS

/** Rust Decimal 的 96 位非负系数上界。 */
const MAX_COEFFICIENT = '79228162514264337593543950335'

/** 只接受无符号十进制字符串；非字符串、零、负数、带指数、空白或超出后端 Decimal 范围的值返回 null。 */
export function parsePositiveDecimal(text: string): PositiveDecimal | null {
  if (typeof text !== 'string') return null
  if (text.length > MAX_INPUT_LENGTH) return null
  const match = UNSIGNED_DECIMAL.exec(text)
  if (!match) return null
  const int = match[1]!.replace(/^0+/, '')
  const frac = (match[2] ?? '').replace(/0+$/, '')
  if (!int && !frac) return null
  if (int.length > MAX_INTEGER_DIGITS || frac.length > MAX_FRACTION_DIGITS) return null
  // 归一化后的系数 = 整数位 + 小数位；形如 0.001 时小数位的前导零属于缩放，去掉再比较量级。
  const coefficient = (int + frac).replace(/^0+/, '')
  if (coefficient.length > MAX_COEFFICIENT.length) return null
  if (coefficient.length === MAX_COEFFICIENT.length && coefficient > MAX_COEFFICIENT) return null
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
