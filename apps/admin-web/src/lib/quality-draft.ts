import type { CheckKind, PlanSpec, Selection, Budget } from '@/api/quality'
import type { LineItem } from '@/api/catalog'
import { CHECK_KINDS, checkKindLabel, checkKindConfigured } from './quality-format'

// 表单草稿 ↔ PlanSpec。
//
// 规则必须与 crates/quality-jobs/src/domain.rs 的 PlanSpec::validate 一致；
// 服务端仍是最终判定，这里只提前拦住明显不合法的输入，并给出可读原因。
// 数值在表单里保持字符串：不把用户输入悄悄变成 0 或 NaN。
//
// 注意：名称上限按 UTF-8 字节计算（Rust 的 String::len），不是字符数。
// 中文名称约 67 字就会超过 200 字节，这里与服务端保持一致。

export type CheckMode = 'off' | 'optional' | 'required'

export interface CheckDraft {
  kind: CheckKind
  mode: CheckMode
  samples: string
  minimum_samples: string
}

export interface SelectionDraft {
  line_id: string
  group_id: string
  site_name: string
  group_name: string
  model_name: string
  model_key: string
  listed: boolean
  checks: CheckDraft[]
}

export interface BudgetDraft {
  requests: string
  tokens: string
  cost_micros_cny: string
}

export interface PlanDraft {
  name: string
  enabled: boolean
  rounds: string
  interval_seconds: string
  minimum_observation_seconds: string
  sample_observation_ms: string
  periodic_seconds: string
  maximum_concurrency: string
  round_requests: string
  round_timeout_seconds: string
  request_timeout_seconds: string
  line_budget: BudgetDraft
  plan_budget: BudgetDraft
  cache_enabled: boolean
  cache_minimum_hits: string
  cache_maximum_latency_ms: string
  selections: SelectionDraft[]
}

export interface DraftError {
  /** 字段路径；标量用字段名，线路测项用 selection.<line_id>.<kind>.<field>。 */
  field: string
  message: string
}

export type BuildResult =
  | { ok: true; spec: PlanSpec; warnings: string[] }
  | { ok: false; errors: DraftError[]; warnings: string[] }

const DEFAULTS: Record<CheckKind, { mode: CheckMode; samples: string; minimum: string }> = {
  availability: { mode: 'required', samples: '1', minimum: '1' },
  candy: { mode: 'required', samples: '3', minimum: '3' },
  cache_stability: { mode: 'required', samples: '3', minimum: '3' },
  model_authenticity: { mode: 'off', samples: '3', minimum: '3' },
  veridrop: { mode: 'off', samples: '1', minimum: '1' },
  html_drawing: { mode: 'off', samples: '1', minimum: '1' },
  image_generation: { mode: 'off', samples: '1', minimum: '1' },
}

export function defaultChecks(): CheckDraft[] {
  return CHECK_KINDS.map(({ kind }) => {
    const preset = DEFAULTS[kind]
    return {
      kind,
      mode: preset.mode,
      samples: preset.samples,
      minimum_samples: preset.minimum,
    }
  })
}

export function emptyBudget(): BudgetDraft {
  return { requests: '300', tokens: '1228800', cost_micros_cny: '3000000' }
}

export function emptyDraft(): PlanDraft {
  return {
    name: '',
    enabled: false,
    rounds: '3',
    interval_seconds: '60',
    minimum_observation_seconds: '120',
    sample_observation_ms: '500',
    periodic_seconds: '',
    maximum_concurrency: '2',
    round_requests: '8',
    round_timeout_seconds: '10',
    request_timeout_seconds: '3',
    line_budget: { requests: '30', tokens: '122880', cost_micros_cny: '300000' },
    plan_budget: emptyBudget(),
    cache_enabled: true,
    cache_minimum_hits: '1',
    cache_maximum_latency_ms: '2000',
    selections: [],
  }
}

/** 默认新建方案是停用的：启用是一次显式决定，和入库规则的口径一致。 */
export function emptyDraftFor(key: string): PlanDraft {
  return { ...emptyDraft(), name: key ? `${key} 方案` : '' }
}

export function draftFromSpec(spec: PlanSpec): PlanDraft {
  return {
    name: spec.name,
    enabled: spec.enabled,
    rounds: String(spec.rounds),
    interval_seconds: String(spec.interval_seconds),
    minimum_observation_seconds: String(spec.minimum_observation_seconds),
    sample_observation_ms: String(spec.sample_observation_ms),
    periodic_seconds: spec.periodic_seconds === null ? '' : String(spec.periodic_seconds),
    maximum_concurrency: String(spec.maximum_concurrency),
    round_requests: String(spec.round_requests),
    round_timeout_seconds: String(spec.round_timeout_seconds),
    request_timeout_seconds: String(spec.request_timeout_seconds),
    line_budget: {
      requests: String(spec.line_budget.requests),
      tokens: String(spec.line_budget.tokens),
      cost_micros_cny: String(spec.line_budget.cost_micros_cny),
    },
    plan_budget: {
      requests: String(spec.plan_budget.requests),
      tokens: String(spec.plan_budget.tokens),
      cost_micros_cny: String(spec.plan_budget.cost_micros_cny),
    },
    cache_enabled: spec.cache_policy !== null,
    cache_minimum_hits: String(spec.cache_policy?.minimum_hits ?? 1),
    cache_maximum_latency_ms: String(spec.cache_policy?.maximum_latency_ms ?? 2000),
    selections: spec.selections.map((selection) => ({
      line_id: selection.line_id,
      group_id: selection.group_id,
      site_name: '',
      group_name: '',
      model_name: '',
      model_key: '',
      listed: false,
      checks: CHECK_KINDS.map(({ kind }) => {
        const found = selection.checks.find((check) => check.kind === kind)
        const preset = DEFAULTS[kind]
        if (!found) {
          return {
            kind,
            mode: 'off',
            samples: preset.samples,
            minimum_samples: preset.minimum,
          }
        }
        return {
          kind,
          mode: found.required ? 'required' : 'optional',
          samples: String(found.samples),
          minimum_samples: String(found.minimum_samples),
        }
      }),
    })),
  }
}

/** 从目录行加入一条线路；同一 line_id 只能出现一次。 */
export function selectionFromLine(line: LineItem): SelectionDraft {
  return {
    line_id: line.id,
    group_id: line.group_id,
    site_name: line.site_name,
    group_name: line.group_name,
    model_name: line.model_name,
    model_key: line.model_key,
    listed: line.listed,
    checks: defaultChecks(),
  }
}

function byteLength(text: string): number {
  return new TextEncoder().encode(text).length
}

function hasControl(text: string): boolean {
  return /[\u0000-\u001f\u007f]/.test(text)
}

function intIn(value: string, min: number, max: number): number | null {
  const text = value.trim()
  if (!/^\d+$/.test(text)) return null
  const parsed = Number(text)
  if (!Number.isSafeInteger(parsed) || parsed < min || parsed > max) return null
  return parsed
}

function budgetFrom(
  draft: BudgetDraft,
  field: string,
  errors: DraftError[],
): Budget | null {
  const requests = intIn(draft.requests, 1, 1_000_000)
  const tokens = intIn(draft.tokens, 1, 1_000_000_000_000)
  const cost = intIn(draft.cost_micros_cny, 1, 1_000_000_000_000)
  if (requests === null) {
    errors.push({ field: `${field}.requests`, message: '请求次数必须是 1–1,000,000 的整数' })
  }
  if (tokens === null) {
    errors.push({ field: `${field}.tokens`, message: '令牌上限必须是 1–1,000,000,000,000 的整数' })
  }
  if (cost === null) {
    errors.push({
      field: `${field}.cost_micros_cny`,
      message: '费用上限必须是 1–1,000,000,000,000 的整数（人民币微元）',
    })
  }
  if (requests === null || tokens === null || cost === null) return null
  return { requests, tokens, cost_micros_cny: cost }
}

export function buildSpec(draft: PlanDraft): BuildResult {
  const errors: DraftError[] = []
  const warnings: string[] = []

  const name = draft.name
  if (name.trim() === '') {
    errors.push({ field: 'name', message: '请填写方案名称' })
  } else if (byteLength(name) > 200) {
    errors.push({ field: 'name', message: '方案名称最多 200 字节（中文约 66 字）' })
  } else if (hasControl(name)) {
    errors.push({ field: 'name', message: '方案名称不能包含换行或控制字符' })
  }

  const rounds = intIn(draft.rounds, 1, 20)
  if (rounds === null) errors.push({ field: 'rounds', message: '轮次必须是 1–20 的整数' })

  const interval = intIn(draft.interval_seconds, 1, 86_400)
  if (interval === null) {
    errors.push({ field: 'interval_seconds', message: '轮间隔必须是 1–86,400 秒的整数' })
  }

  const observation = intIn(draft.minimum_observation_seconds, 0, 604_800)
  if (observation === null) {
    errors.push({
      field: 'minimum_observation_seconds',
      message: '最小观察窗必须是 0–604,800 秒的整数',
    })
  }

  const roundTimeout = intIn(draft.round_timeout_seconds, 1, 55)
  if (roundTimeout === null) {
    errors.push({ field: 'round_timeout_seconds', message: '整轮时限必须是 1–55 秒的整数' })
  }

  const requestTimeout = intIn(draft.request_timeout_seconds, 1, 10)
  if (requestTimeout === null) {
    errors.push({ field: 'request_timeout_seconds', message: '单请求时限必须是 1–10 秒的整数' })
  }

  const sampleObservation = intIn(draft.sample_observation_ms, 0, Number.MAX_SAFE_INTEGER)
  if (sampleObservation === null) {
    errors.push({ field: 'sample_observation_ms', message: '样本观察时长必须是非负整数毫秒' })
  } else if (roundTimeout !== null && sampleObservation > roundTimeout * 1_000) {
    errors.push({
      field: 'sample_observation_ms',
      message: '样本观察时长不能超过整轮时限',
    })
  }

  const periodic =
    draft.periodic_seconds.trim() === '' ? null : intIn(draft.periodic_seconds, 60, 604_800)
  if (draft.periodic_seconds.trim() !== '' && periodic === null) {
    errors.push({ field: 'periodic_seconds', message: '周期必须是 60–604,800 秒的整数，留空表示仅手动' })
  }
  if (periodic !== null) {
    warnings.push('周期执行还需要受信登记里的周期许可；方案字段本身不能授予周期权限。')
  }

  const concurrency = intIn(draft.maximum_concurrency, 1, 8)
  if (concurrency === null) {
    errors.push({ field: 'maximum_concurrency', message: '计划并发必须是 1–8 的整数' })
  }

  const roundRequests = intIn(draft.round_requests, 1, 128)
  if (roundRequests === null) {
    errors.push({ field: 'round_requests', message: '每轮请求数必须是 1–128 的整数' })
  }

  const lineBudget = budgetFrom(draft.line_budget, 'line_budget', errors)
  const planBudget = budgetFrom(draft.plan_budget, 'plan_budget', errors)

  let cachePolicy: PlanSpec['cache_policy'] = null
  if (draft.cache_enabled) {
    const minimumHits = intIn(draft.cache_minimum_hits, 1, 4_294_967_295)
    const maximumLatency = intIn(
      draft.cache_maximum_latency_ms,
      1,
      Number.MAX_SAFE_INTEGER,
    )
    if (minimumHits === null) {
      errors.push({
        field: 'cache_minimum_hits',
        message: '缓存最小命中次数必须是至少 1 的整数',
      })
    }
    if (maximumLatency === null) {
      errors.push({
        field: 'cache_maximum_latency_ms',
        message: '缓存最大延迟必须是至少 1 的整数毫秒',
      })
    }
    if (minimumHits !== null && maximumLatency !== null) {
      cachePolicy = { minimum_hits: minimumHits, maximum_latency_ms: maximumLatency }
    }
  }

  if (draft.selections.length === 0) {
    errors.push({ field: 'selections', message: '至少选择一条目录线路' })
  } else if (draft.selections.length > 32) {
    errors.push({ field: 'selections', message: '最多 32 条线路' })
  }

  const seen = new Set<string>()
  const selections: Selection[] = []
  for (const selection of draft.selections) {
    const prefix = `selection.${selection.line_id}`
    if (!selection.line_id || !selection.group_id) {
      errors.push({ field: prefix, message: '线路缺少服务端标识，请从目录重新选择' })
      continue
    }
    if (seen.has(selection.line_id)) {
      errors.push({ field: prefix, message: '同一线路只能出现一次' })
      continue
    }
    seen.add(selection.line_id)

    const checks = selection.checks.filter((check) => check.mode !== 'off')
    if (checks.length === 0) {
      errors.push({ field: `${prefix}.checks`, message: '每条线路至少选择一个测项' })
      continue
    }
    if (!checks.some((check) => check.mode === 'required')) {
      errors.push({ field: `${prefix}.checks`, message: '每条线路至少有一个必测项' })
    }

    const built: Selection['checks'] = []
    for (const check of checks) {
      const field = `${prefix}.${check.kind}`
      const samples = intIn(check.samples, 1, 32)
      if (samples === null) {
        errors.push({ field: `${field}.samples`, message: '样本数必须是 1–32 的整数' })
        continue
      }
      const minimum = intIn(check.minimum_samples, 1, samples)
      if (minimum === null) {
        errors.push({
          field: `${field}.minimum_samples`,
          message: '最小样本数必须是 1 到样本数之间的整数',
        })
        continue
      }
      if (check.mode === 'required' && !checkKindConfigured(check.kind)) {
        warnings.push(
          `「${checkKindLabel(check.kind)}」尚未接线；设为必测时执行只会得到未配置，不能算通过。`,
        )
      }
      built.push({
        kind: check.kind,
        required: check.mode === 'required',
        samples,
        minimum_samples: minimum,
      })
    }

    if (built.length > 0) {
      selections.push({
        line_id: selection.line_id,
        group_id: selection.group_id,
        checks: built,
      })
    }
  }

  if (
    lineBudget &&
    planBudget &&
    lineBudget.requests * Math.max(draft.selections.length, 1) > planBudget.requests
  ) {
    warnings.push('各线路预算之和超过计划预算；超出部分会被计划预算拦住。')
  }

  if (errors.length > 0) return { ok: false, errors, warnings }
  if (
    rounds === null ||
    interval === null ||
    observation === null ||
    sampleObservation === null ||
    concurrency === null ||
    roundRequests === null ||
    roundTimeout === null ||
    requestTimeout === null ||
    !lineBudget ||
    !planBudget
  ) {
    // 上面的分支已经记录了错误；保持“先报错、不提交”的行为。
    return { ok: false, errors, warnings }
  }

  return {
    ok: true,
    warnings,
    spec: {
      name,
      enabled: draft.enabled,
      selections,
      rounds,
      interval_seconds: interval,
      minimum_observation_seconds: observation,
      sample_observation_ms: sampleObservation,
      periodic_seconds: periodic,
      maximum_concurrency: concurrency,
      round_requests: roundRequests,
      round_timeout_seconds: roundTimeout,
      request_timeout_seconds: requestTimeout,
      line_budget: lineBudget,
      plan_budget: planBudget,
      cache_policy: cachePolicy,
    },
  }
}

/** 表单错误按字段取第一条，供输入框内联显示。 */
export function errorFor(errors: readonly DraftError[], field: string): string | null {
  return errors.find((error) => error.field === field)?.message ?? null
}

/** 草稿里的线路名称缓存：方案只保存 ID，名称来自本次检索或回执快照。 */
export function nameMapOf(draft: PlanDraft): Record<string, string> {
  const names: Record<string, string> = {}
  for (const selection of draft.selections) {
    if (selection.model_name) names[selection.line_id] = selection.model_name
  }
  return names
}
