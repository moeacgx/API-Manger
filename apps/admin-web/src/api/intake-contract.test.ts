import { expect, it } from 'vitest'
import { fetchLineEligibility } from './intake'

it('目录资格响应从 quote 读取折算倍率，保留后端资格与原因', async () => {
  const fetchImpl = (async () => new Response(JSON.stringify({
    eligible: true,
    reasons: [],
    quote: { state: 'comparable', nominal_multiplier: '2', effective_multiplier: '0.2' },
  }), { status: 200 })) as typeof fetch
  expect(await fetchLineEligibility('fixture', '0.25', 'synthetic-only', { fetchImpl }))
    .toEqual({ eligible: true, reasons: [], effective_multiplier: '0.2' })
})
