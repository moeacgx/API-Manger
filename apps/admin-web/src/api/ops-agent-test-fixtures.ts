// 测试专用的合成任务/运行/设置夹具；只被测试导入，不进入页面运行路径。
import { parseJobRef, parseRun, parseSetting, type JobRef, type Run } from './ops-agent-contract'

export const CREATED = '2026-12-06T01:00:00Z'
// 固定为远期，避免测试在本机时间跨过当天后把预览误判为到期。
export const EXPIRES = '2030-01-01T00:00:00Z'

export function jobWire(over: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    job_id: 'job-1',
    rule_id: 'rule-18',
    rule_version: 3,
    plan_version: 2,
    instance_id: 1,
    line_id: 'line-1',
    model_key: 'gpt-5.2-sol',
    target_instance: '启明 API',
    target_group: '优享 Pro',
    confirmed_tags: ['codex'],
    simulated: true,
    ...over,
  }
}

export function job(over: Record<string, unknown> = {}): JobRef {
  return parseJobRef(jobWire(over))
}

export function previewedRunWire(over: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    id: 'run-1',
    revision: 1,
    status: 'previewed',
    created_at: CREATED,
    expires_at: EXPIRES,
    job: jobWire(),
    events: [
      { kind: 'matched', at: CREATED },
      { kind: 'tags_checked', at: CREATED },
      { kind: 'group_proposed', at: CREATED },
    ],
    approval_version: null,
    binding_status: null,
    ...over,
  }
}

export function awaitingRunWire(over: Record<string, unknown> = {}): Record<string, unknown> {
  return previewedRunWire({
    revision: 2,
    status: 'awaiting_approval',
    events: [
      { kind: 'matched', at: CREATED },
      { kind: 'tags_checked', at: CREATED },
      { kind: 'group_proposed', at: CREATED },
      { kind: 'submitted', at: CREATED },
    ],
    ...over,
  })
}

export function queuedRunWire(over: Record<string, unknown> = {}): Record<string, unknown> {
  return awaitingRunWire({
    revision: 3,
    status: 'queued',
    approval_version: 7,
    binding_status: 'queued',
    events: [
      { kind: 'matched', at: CREATED },
      { kind: 'tags_checked', at: CREATED },
      { kind: 'group_proposed', at: CREATED },
      { kind: 'submitted', at: CREATED },
      { kind: 'approved', at: CREATED },
    ],
    ...over,
  })
}

export function rejectedRunWire(over: Record<string, unknown> = {}): Record<string, unknown> {
  return awaitingRunWire({
    revision: 3,
    status: 'rejected',
    events: [
      { kind: 'matched', at: CREATED },
      { kind: 'tags_checked', at: CREATED },
      { kind: 'group_proposed', at: CREATED },
      { kind: 'submitted', at: CREATED },
      { kind: 'rejected', at: CREATED },
    ],
    ...over,
  })
}

export function run(value: Record<string, unknown> = previewedRunWire()): Run {
  return parseRun(value)
}

export const parsedJob = (over: Record<string, unknown> = {}) => job(over)
export const parsedRun = (over: Record<string, unknown> = {}) => run(previewedRunWire(over))

export function settingWire(over: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    instance_id: 1,
    instance_label: '启明 API',
    enabled: false,
    preview_ttl_minutes: 15,
    revision: 0,
    can_manage: true,
    ...over,
  }
}

export const parsedSetting = (over: Record<string, unknown> = {}) => parseSetting(settingWire(over))
