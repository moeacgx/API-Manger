/**
 * 把一次执行的逐线路明细绑定到正式队列任务。
 *
 * 只认线路上真实出现的 job_id：缺失、错绑、串执行或任务互换都必须抛错，
 * 不能只看总数或全局队列文字。E2E 用返回的 jobId 逐行对照同一执行的面板。
 */
export function bindExecutionJobs({ execution, items, jobs, expected }) {
  const byJobId = new Map(jobs.map((job) => [job.id, job]))
  const used = new Set()
  return expected.map(({ lineId, modelKey, outcome }) => {
    const matches = items.filter((item) => item.line_id === lineId)
    if (matches.length !== 1) {
      throw new Error(`执行明细中线路 ${lineId} 出现 ${matches.length} 次`)
    }
    const item = matches[0]
    if (item.outcome !== outcome) {
      throw new Error(`线路 ${lineId} 结论 ${item.outcome} 与期望 ${outcome} 不一致`)
    }
    if (item.outcome === 'excluded') {
      if (item.job_id !== null) {
        throw new Error(`被排除的线路 ${lineId} 不应带任务 ID`)
      }
      return { lineId, modelKey, jobId: null, outcome }
    }
    if (typeof item.job_id !== 'string' || item.job_id.length === 0) {
      throw new Error(`线路 ${lineId} 缺少正式任务 ID`)
    }
    if (used.has(item.job_id)) {
      throw new Error(`任务 ${item.job_id} 被重复绑定`)
    }
    const job = byJobId.get(item.job_id)
    if (!job) {
      throw new Error(`任务 ${item.job_id} 不在同一次执行的队列中`)
    }
    if (job.candidate?.line_id !== lineId) {
      throw new Error(`任务 ${item.job_id} 绑定了其他线路`)
    }
    if (job.candidate?.model_key !== modelKey) {
      throw new Error(`任务 ${item.job_id} 绑定了其他请求模型`)
    }
    if (job.rule_id !== execution.rule_id || job.rule_version !== execution.rule_version) {
      throw new Error(`任务 ${item.job_id} 不属于本次执行`)
    }
    used.add(item.job_id)
    return { lineId, modelKey, jobId: item.job_id, outcome }
  })
}
