// 离线负面对照：证明逐线路任务绑定会拒绝缺失、错绑、串执行与互换的假阳性。
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { bindExecutionJobs } from './m1-binding.mjs'

const execution = { id: 'e1', rule_id: 'r1', rule_version: 4 }
const expected = [
  { lineId: 'l-pass', modelKey: 'simulation/pass', outcome: 'created' },
  { lineId: 'l-expensive', modelKey: 'simulation/expensive', outcome: 'excluded' },
  { lineId: 'l-fail', modelKey: 'simulation/fail', outcome: 'created' },
]

function job(id, lineId, modelKey, overrides = {}) {
  return {
    id,
    rule_id: 'r1',
    rule_version: 4,
    candidate: { line_id: lineId, model_key: modelKey },
    ...overrides,
  }
}

function items() {
  return [
    { line_id: 'l-pass', outcome: 'created', job_id: 'j-pass' },
    { line_id: 'l-expensive', outcome: 'excluded', job_id: null },
    { line_id: 'l-fail', outcome: 'created', job_id: 'j-fail' },
  ]
}

function jobs() {
  return [
    job('j-pass', 'l-pass', 'simulation/pass'),
    job('j-fail', 'l-fail', 'simulation/fail'),
  ]
}

test('逐线路绑定执行明细与真实队列任务', () => {
  const bindings = bindExecutionJobs({ execution, items: items(), jobs: jobs(), expected })
  assert.deepEqual(
    bindings.map((binding) => [binding.lineId, binding.jobId]),
    [
      ['l-pass', 'j-pass'],
      ['l-expensive', null],
      ['l-fail', 'j-fail'],
    ],
  )
})

test('负面对照：缺少正式任务 ID 会被拒绝', () => {
  const broken = items()
  broken[0].job_id = null
  assert.throws(
    () => bindExecutionJobs({ execution, items: broken, jobs: jobs(), expected }),
    /缺少正式任务 ID/,
  )
})

test('负面对照：队列里找不到对应任务会被拒绝', () => {
  assert.throws(
    () => bindExecutionJobs({
      execution,
      items: items(),
      jobs: [job('j-pass', 'l-pass', 'simulation/pass')],
      expected,
    }),
    /不在同一次执行的队列中/,
  )
})

test('负面对照：任务互换会被线路绑定拒绝', () => {
  const swapped = [
    job('j-pass', 'l-fail', 'simulation/fail'),
    job('j-fail', 'l-pass', 'simulation/pass'),
  ]
  assert.throws(
    () => bindExecutionJobs({ execution, items: items(), jobs: swapped, expected }),
    /绑定了其他线路/,
  )
})

test('负面对照：错绑到其他请求模型会被拒绝', () => {
  const wrong = [
    job('j-pass', 'l-pass', 'simulation/fail'),
    job('j-fail', 'l-fail', 'simulation/fail'),
  ]
  assert.throws(
    () => bindExecutionJobs({ execution, items: items(), jobs: wrong, expected }),
    /绑定了其他请求模型/,
  )
})

test('负面对照：串执行的队列任务会被拒绝', () => {
  const otherExecution = [
    job('j-pass', 'l-pass', 'simulation/pass', { rule_version: 3 }),
    job('j-fail', 'l-fail', 'simulation/fail'),
  ]
  assert.throws(
    () => bindExecutionJobs({ execution, items: items(), jobs: otherExecution, expected }),
    /不属于本次执行/,
  )
})

test('负面对照：被排除线路带任务 ID 会被拒绝', () => {
  const broken = items()
  broken[1].job_id = 'j-pass'
  assert.throws(
    () => bindExecutionJobs({ execution, items: broken, jobs: jobs(), expected }),
    /不应带任务 ID/,
  )
})
