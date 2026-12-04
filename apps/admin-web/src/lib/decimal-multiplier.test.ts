import { describe, expect, it } from 'vitest'
import {
  MAX_FRACTION_DIGITS,
  MAX_INPUT_LENGTH,
  MAX_INTEGER_DIGITS,
  compareDecimal,
  parsePositiveDecimal,
} from './decimal-multiplier'

// Rust Decimal 1.43.0 是 96 位非负系数；后端 QuoteInput::evaluate 输出 normalize().to_string()。
const MAX_COEFFICIENT = '79228162514264337593543950335'
const MAX_SCALED = '7922816251426433759354395033.5' // 同一系数的缩放写法（÷10）
const MAX_AT_FULL_SCALE = '7.9228162514264337593543950335' // 同一系数放在 28 位小数上
const MIN_TINY = `0.${'0'.repeat(27)}1` // 1e-28，最小可表示小数位

describe('折算倍率的十进制解析边界', () => {
  it('接受 96 位系数上界、同系数缩放与最小 1e-28 文本', () => {
    expect(parsePositiveDecimal(MAX_COEFFICIENT)).toEqual({ int: MAX_COEFFICIENT, frac: '' })
    expect(parsePositiveDecimal(MAX_SCALED)).toEqual({
      int: '7922816251426433759354395033',
      frac: '5',
    })
    expect(parsePositiveDecimal(MAX_AT_FULL_SCALE)).toEqual({
      int: '7',
      frac: '9228162514264337593543950335',
    })
    expect(parsePositiveDecimal(MIN_TINY)).toEqual({ int: '', frac: `${'0'.repeat(27)}1` })
  })

  it('拒绝系数比 96 位上界大一的值：整数、缩放与满位写法都不接受', () => {
    expect(parsePositiveDecimal('79228162514264337593543950336')).toBeNull()
    expect(parsePositiveDecimal('7922816251426433759354395033.6')).toBeNull()
    expect(parsePositiveDecimal('7.9228162514264337593543950336')).toBeNull()
  })

  it('29 个 9 不是后端上界，同样拒绝', () => {
    expect(parsePositiveDecimal('9'.repeat(29))).toBeNull()
  })

  it('原始文本超过长度上界即拒绝，不再接受无上限补零', () => {
    expect(MAX_INPUT_LENGTH).toBe(MAX_INTEGER_DIGITS + 1 + MAX_FRACTION_DIGITS)
    const padded = `${'0'.repeat(100)}0.20`
    expect(padded.length).toBeGreaterThan(MAX_INPUT_LENGTH)
    expect(parsePositiveDecimal(padded)).toBeNull()
  })

  it('长度上界内的等价写法仍归一为同一数值，刚过界即视为不受限输入', () => {
    expect(parsePositiveDecimal('0.20')).toEqual({ int: '', frac: '2' })
    expect(parsePositiveDecimal('0.2')).toEqual({ int: '', frac: '2' })
    expect(compareDecimal(parsePositiveDecimal('0.20')!, parsePositiveDecimal('0.2')!)).toBe(0)

    const atLimit = `${'0'.repeat(MAX_INPUT_LENGTH - 4)}0.20`
    expect(atLimit).toHaveLength(MAX_INPUT_LENGTH)
    expect(parsePositiveDecimal(atLimit)).toEqual({ int: '', frac: '2' })
    expect(parsePositiveDecimal(`${'0'.repeat(MAX_INPUT_LENGTH - 3)}0.20`)).toBeNull()
  })

  it('拒绝空白、符号、指数、零、尾随点与小数位/整数位超界的文本', () => {
    for (const text of [
      ' 0.20',
      '0.20 ',
      '0. 20',
      '+0.2',
      '-0.5',
      '1e-3',
      '1E-3',
      '0',
      '0.000',
      '0.',
      '0.20.',
      '.5',
      `0.${'0'.repeat(28)}1`, // 29 位小数
      `0.${'1'.repeat(29)}`, // 29 位小数
      `1${'0'.repeat(29)}`, // 30 位整数
    ]) {
      expect(parsePositiveDecimal(text), text).toBeNull()
    }
    expect(parsePositiveDecimal(`0.${'1'.repeat(28)}`)).toEqual({
      int: '',
      frac: '1'.repeat(28),
    })
  })

  it('非字符串输入在访问属性或做任何转换之前就被拒绝', () => {
    const stringifiable = { toString: () => '0.2', valueOf: () => '0.2' }
    const hostile = {
      get length(): number {
        throw new Error('不应读取 length')
      },
      toString(): string {
        throw new Error('不应做字符串转换')
      },
    }
    const probes: [string, unknown][] = [
      ['number', 0.2],
      ['integer', 2],
      ['array', [0.2]],
      ['string-array', ['0.2']],
      ['object', stringifiable],
      ['boxed string', new String('0.2')],
      ['hostile', hostile],
    ]
    for (const [label, value] of probes) {
      expect(() => parsePositiveDecimal(value as unknown as string), label).not.toThrow()
      expect(parsePositiveDecimal(value as unknown as string), label).toBeNull()
    }

    // 合法等价字符串仍接受并判为并列。
    expect(parsePositiveDecimal('0.20')).toEqual({ int: '', frac: '2' })
    expect(parsePositiveDecimal('0.2')).toEqual({ int: '', frac: '2' })
    expect(compareDecimal(parsePositiveDecimal('0.20')!, parsePositiveDecimal('0.2')!)).toBe(0)
  })

  it('数值相同返回并列，不同则给出精确十进制顺序', () => {
    const scaled = parsePositiveDecimal(MAX_SCALED)!
    const max = parsePositiveDecimal(MAX_COEFFICIENT)!
    expect(compareDecimal(scaled, max)).toBe(-1)
    expect(compareDecimal(max, scaled)).toBe(1)
    expect(compareDecimal(max, max)).toBe(0)
    expect(compareDecimal(parsePositiveDecimal('0.09')!, parsePositiveDecimal('0.1')!)).toBe(-1)
  })
})
