import type { GroupCatalogRow } from '@/api/catalog'
import { fetchGroupAvailability } from '@/api/quality'
import { fetchCatalogTargets, fetchTrafficHistory } from '@/api/traffic'

export interface GroupReading {
  model: string
  recorded: number
  rate?: string
  latency?: string
  cache?: string
  samples: number
}

type ReadingMap = Map<string, GroupReading>
const percentage = (ratio: number) => `${(ratio * 100).toFixed(1)}%`
const duration = (ms: number) => ms < 1000 ? `${Math.round(ms)} ms` : `${(ms / 1000).toFixed(2)} s`

function visibleLines(rows: GroupCatalogRow[], model: string | undefined) {
  const lines = new Map<string, { row: GroupCatalogRow; name: string }>()
  for (const row of rows) {
    if (row.collection_state !== 'collected' || !row.site_id || !row.group_id) continue
    for (const entry of row.models) {
      if (entry.line_id && (!model || entry.key === model)) lines.set(entry.line_id, { row, name: entry.name })
    }
  }
  return lines
}

function groupIds(lines: ReturnType<typeof visibleLines>) {
  return [...new Set(Array.from(lines.values(), line => line.row.group_id!))]
}

export async function trialReadings(rows: GroupCatalogRow[], model: string | undefined, signal: AbortSignal) {
  const lines = visibleLines(rows.filter(row => row.has_token), model)
  const values: ReadingMap = new Map()
  if (!lines.size) return values
  const summaries = await fetchGroupAvailability(groupIds(lines), model, signal)
  for (const item of summaries) {
    const line = lines.get(item.line_id)
    const recorded = Date.parse(item.recorded_at)
    if (!line || item.site_id !== line.row.site_id || item.group_id !== line.row.group_id
      || !Number.isFinite(recorded) || !Number.isSafeInteger(item.samples) || item.samples <= 0
      || !Number.isSafeInteger(item.passed) || item.passed < 0 || item.passed > item.samples) continue
    values.set(line.row.row_id, {
      model: line.name, recorded, samples: item.samples, rate: percentage(item.passed / item.samples),
      latency: item.p95_ms != null && Number.isFinite(item.p95_ms) && item.p95_ms > 0 ? duration(item.p95_ms) : undefined,
    })
  }
  return values
}

// 同组多条线路只展示最近的有效窗口，避免合并不同线路、不同窗口的百分位。
export async function downstreamReadings(rows: GroupCatalogRow[], model: string | undefined, signal: AbortSignal) {
  const lines = visibleLines(rows, model)
  const values: ReadingMap = new Map()
  if (!lines.size) return values
  const targets = await fetchCatalogTargets(groupIds(lines), model, signal)
  for (let i = 0; i < targets.length && !signal.aborted; i += 4) {
    const pages = await Promise.allSettled(targets.slice(i, i + 4).map(target =>
      fetchTrafficHistory(target, { catalog: true, limit: 20 }, { signal })))
    for (const page of pages) {
      if (page.status !== 'fulfilled') continue
      const link = page.value.catalog_link
      if (!link) continue
      const line = lines.get(link.line_id)
      if (!line) continue
      const id = line.row.row_id
      for (const item of page.value.items) {
        const stats = item.metrics
        const recorded = item.window.end * 1000
        if (item.window.start < link.since || item.state !== 'Observed' || item.late || item.conflicting
          || item.metadata.partial || !stats || !stats.live_events || stats.legacy_events || !stats.attempts
          || recorded > 8640000000000000 || (values.get(id)?.recorded ?? 0) >= recorded) continue
        const rate = stats.attempt_eligible && stats.successes <= stats.attempt_eligible
          ? percentage(stats.successes / stats.attempt_eligible) : undefined
        const latency = stats.latency_samples && stats.p95_latency_ms ? duration(stats.p95_latency_ms) : undefined
        const cache = stats.usage_samples && stats.cache_request_hit_rate != null
          ? percentage(stats.cache_request_hit_rate) : undefined
        if (rate || latency || cache) values.set(id, { model: line.name, recorded, samples: stats.attempts, rate, latency, cache })
      }
    }
  }
  return values
}
