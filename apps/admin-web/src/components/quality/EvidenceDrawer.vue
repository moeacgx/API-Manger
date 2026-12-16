<script setup lang="ts">
import { computed } from 'vue'
import { ExternalLink, EyeOff, ImageOff, X } from '@lucide/vue'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { isVisibleEvidence } from '@/api/quality'
import type { CheckEvidence, EvidenceItem, EvidenceSample } from '@/api/quality'
import OutputSpeedSummary from '@/components/quality/OutputSpeedSummary.vue'
import {
  formatTokensPerSecond,
  MODE_LABELS,
  sampleSpeed,
  SPEED_EXCLUSION_LABELS,
  summarizeSamples,
  type DimensionState,
  type OutputSpeed,
} from '@/lib/quality-speed'
import type { ComparisonDrawerItem } from '@/lib/quality-comparison'
import { readEvidenceCatalog } from '@/lib/quality-card'
import {
  formatFingerprintProbability,
  formatFingerprintScore,
  readFingerprint,
  type FingerprintView,
} from '@/lib/quality-fingerprint'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from '@/components/ui/dialog'
import { formatTimestamp } from '@/lib/catalog-format'
import {
  checkKindLabel,
  describeReason,
  formatCoverage,
  formatEpochMs,
  formatInt,
  formatMs,
  outcomeCopy,
  sourceCopy,
} from '@/lib/quality-format'

// 证据详情：只展示服务端保存的摘要。不含密钥、响应原文或第三方错误正文。
// 作品端只识别受限引用与媒体类型；这里不执行 HTML，也不加载任意外链。

const props = defineProps<{
  /** 证据列表条目，或渠道对比的逐轮条目（后者不带授权快照，因此没有指纹附录）。 */
  item: EvidenceItem | ComparisonDrawerItem | null
  lineName?: string | null
}>()

const emit = defineEmits<{ close: [] }>()

const evidence = computed(() => props.item?.evidence ?? null)
const source = computed(() =>
  props.item && props.item.source !== null ? sourceCopy(props.item.source) : null,
)
const outcome = computed(() => (props.item ? outcomeCopy(props.item.outcome) : null))

const availability = computed(() => {
  const current = props.item
  const check = current?.evidence?.checks.find(entry => entry.kind === 'availability')
  if (!current?.evidence || !check) return null
  // 对比下钻没有授权快照。历史归属仅取本条可见记录，不能用当前选中对象补全。
  const catalog = current.snapshot !== null ? readEvidenceCatalog(current) : null
  const attempts = check.samples.filter(sample => sample.request_attempted)
  const statuses = new Set(attempts.map(sample => sample.http_status).filter(code => code !== null))
  return {
    catalog: catalog?.groupId === current.evidence.binding.group_id ? catalog : null,
    samples: check.samples.length,
    attempts: attempts.length,
    statuses: [...statuses].join('、'),
  }
})

const artifactChecks = computed<CheckEvidence[]>(() =>
  (evidence.value?.checks ?? []).filter((check) =>
    check.kind === 'veridrop' || check.kind === 'html_drawing' || check.kind === 'image_generation',
  ),
)

// 指纹附录只在与当前可见证据完全一致时出现；校验失败返回空列表，测项状态照常显示。
function fingerprintList(check: CheckEvidence): FingerprintView[] {
  const current = props.item
  // 渠道对比的条目没有授权快照，不满足指纹附录的校验前提：只显示测项状态。
  if (!current || current.snapshot === null || !isVisibleEvidence(current)) return []
  const view = readFingerprint(current, check)
  return view ? [view] : []
}

function close(open: boolean) {
  if (!open) emit('close')
}

function sampleReason(check: CheckEvidence, index: number): string {
  const sample = check.samples[index]
  if (!sample) return '—'
  return describeReason(sample.reason).title
}

// 逐轮测速：只用本轮该测项的全部样本，不跨轮、不跨测项。
// 全部样本都是历史记录（测速上线前）时不显示汇总，样本列仍标出“历史记录”。
function roundSpeed(check: CheckEvidence): OutputSpeed | null {
  if (!check.samples.some((sample) => sample.output_performance !== undefined)) return null
  return summarizeSamples(check.samples, check.kind)
}

function dimensionText(label: string, state: DimensionState | null, format: (value: number) => string): string | null {
  if (state === null) return null
  return state.state === 'ok' ? `${label} ${format(state.value)}` : `${label}：${state.reason}`
}

/** 样本测速单元格：只列适用维度，缺失的写明原因。 */
function sampleSpeedLines(sample: EvidenceSample, kind: CheckEvidence['kind']): string[] {
  const view = sampleSpeed(sample, kind)
  const p = view.performance
  if (!p) return [view.exclusion ? SPEED_EXCLUSION_LABELS[view.exclusion] : '未测得']
  const lines = [MODE_LABELS[p.mode]]
  const average = dimensionText('平均', view.average, formatTokensPerSecond)
  if (average) {
    lines.push(
      view.average?.state === 'ok'
        ? `${average}（${formatInt(p.output_tokens)} token / ${formatMs(p.request_duration_ms)}）`
        : average,
    )
  }
  for (const line of [
    dimensionText('首字后', view.postFirst, formatTokensPerSecond),
    dimensionText('首字', view.firstText, formatMs),
    dimensionText('首张预览', view.firstPreview, formatMs),
    dimensionText('最终成图', view.finalImage, formatMs),
  ]) {
    if (line) lines.push(line)
  }
  return lines
}

function shortHash(value: string | null): string {
  if (!value) return '—'
  return `${value.slice(0, 12)}…`
}
</script>

<template>
  <Dialog :open="item !== null" @update:open="close">
    <DialogContent side="right">
      <header class="flex shrink-0 items-start justify-between gap-4 border-b p-4">
        <div class="min-w-0">
          <DialogTitle>
            <template v-if="item">第 {{ item.round }} 轮证据</template>
            <template v-else>证据详情</template>
          </DialogTitle>
          <DialogDescription class="mt-1">
            只读证据摘要；服务端不保存密钥或响应原文。
          </DialogDescription>
          <div v-if="item" class="mt-2 flex flex-wrap items-center gap-2">
            <Badge v-if="source" :variant="source.tone">
              <component :is="source.icon" aria-hidden="true" />
              {{ source.text }}
            </Badge>
            <Badge v-if="outcome" :variant="outcome.tone">
              <component :is="outcome.icon" aria-hidden="true" />
              {{ outcome.text }}
            </Badge>
          </div>
        </div>
        <DialogClose as-child>
          <Button variant="ghost" size="sm">
            <X aria-hidden="true" />
            <span class="sr-only">关闭证据详情</span>
          </Button>
        </DialogClose>
      </header>

      <div v-if="item && evidence" class="min-h-0 flex-1 space-y-5 overflow-y-auto p-4">
        <dl class="grid gap-2 text-sm sm:grid-cols-2">
          <div>
            <dt class="text-xs font-medium text-muted-foreground">记录时间</dt>
            <dd>{{ formatTimestamp(item.recorded_at) }}</dd>
          </div>
          <div>
            <dt class="text-xs font-medium text-muted-foreground">线路（页面显示名）</dt>
            <dd class="break-all">
              {{ lineName || evidence.binding.request_model || item.line_id }}
              <span class="block font-mono text-xs text-muted-foreground">{{ item.line_id }}</span>
            </dd>
          </div>
          <div>
            <dt class="text-xs font-medium text-muted-foreground">方案版本</dt>
            <dd class="tabular-nums">
              {{ evidence.plan_key }} · v{{ evidence.plan_version }} · 第 {{ evidence.round }} 轮
            </dd>
          </div>
          <div>
            <dt class="text-xs font-medium text-muted-foreground">执行器版本</dt>
            <dd class="font-mono">{{ evidence.executor_version }}</dd>
          </div>
          <div>
            <dt class="text-xs font-medium text-muted-foreground">请求数</dt>
            <dd class="tabular-nums">{{ formatInt(evidence.requests_used) }}</dd>
          </div>
          <div>
            <dt class="text-xs font-medium text-muted-foreground">入库资格</dt>
            <dd>否（本片不签发；不会自动入库）</dd>
          </div>
        </dl>

        <section aria-labelledby="evidence-binding" class="space-y-2">
          <h3 id="evidence-binding" class="text-sm font-semibold">{{ availability ? '可用性 · 请求排障' : '绑定与时间' }}</h3>
          <dl class="grid gap-1 rounded-md border bg-muted/30 p-3 text-xs sm:grid-cols-2">
            <template v-if="availability">
              <div>
                <dt class="text-muted-foreground">站点（目录归属）</dt>
                <dd class="break-all">{{ availability.catalog?.siteName ?? '未提供' }}</dd>
              </div>
              <div>
                <dt class="text-muted-foreground">上游分组（目录归属）</dt>
                <dd class="break-all">{{ availability.catalog?.groupName ?? '未提供' }}</dd>
              </div>
            </template>
            <div>
              <dt class="text-muted-foreground">请求模型（绑定配置）</dt>
              <dd class="font-mono break-all">{{ evidence.binding.request_model || '未记录' }}</dd>
            </div>
            <div>
              <dt class="text-muted-foreground">期望标准模型（绑定配置）</dt>
              <dd class="font-mono break-all">{{ evidence.binding.expected_model || '未记录' }}</dd>
            </div>
            <div>
              <dt class="text-muted-foreground">映射版本</dt>
              <dd class="font-mono break-all">{{ evidence.binding.mapping_version || '未记录' }}</dd>
            </div>
            <div>
              <dt class="text-muted-foreground">分组 ID</dt>
              <dd class="font-mono break-all">{{ evidence.binding.group_id }}</dd>
            </div>
            <template v-if="availability">
              <div>
                <dt class="text-muted-foreground">尝试请求的样本 / 总样本</dt>
                <dd class="tabular-nums">{{ availability.samples ? `${availability.attempts} / ${availability.samples}` : '无样本' }}</dd>
              </div>
              <div>
                <dt class="text-muted-foreground">样本记录的 HTTP 状态码</dt>
                <dd class="break-words tabular-nums">{{ availability.statuses || '未记录' }}</dd>
              </div>
            </template>
            <div>
              <dt class="text-muted-foreground">开始</dt>
              <dd>{{ formatEpochMs(evidence.started_at_ms) }}</dd>
            </div>
            <div>
              <dt class="text-muted-foreground">结束</dt>
              <dd>{{ formatEpochMs(evidence.ended_at_ms) }}</dd>
            </div>
            <div>
              <dt class="text-muted-foreground">整轮用时</dt>
              <dd>{{ formatMs(evidence.duration_ms) }} / 上限 {{ formatMs(evidence.maximum_duration_ms) }}</dd>
            </div>
            <div>
              <dt class="text-muted-foreground">证据 ID</dt>
              <dd class="font-mono tabular-nums">{{ item.id }} · 任务 {{ item.job_id }}</dd>
            </div>
          </dl>
          <p v-if="availability" class="text-xs leading-relaxed text-muted-foreground">
            本轮证据未记录所用账号、实际发出的模型名、响应模型名或参数转换过程。仅凭绑定配置和 HTTP 状态无法判断是否改写了请求，也无法验证模型身份。
          </p>
        </section>

        <section aria-labelledby="evidence-checks" class="space-y-3">
          <h3 id="evidence-checks" class="text-sm font-semibold">
            测项（{{ evidence.checks.length }}）
          </h3>

          <div
            v-for="check in evidence.checks"
            :key="check.kind"
            class="rounded-lg border bg-card"
          >
            <div class="flex flex-wrap items-center justify-between gap-2 border-b p-3">
              <div>
                <p class="text-sm font-medium">
                  {{ checkKindLabel(check.kind) }}
                  <span v-if="check.required" class="ml-1 text-xs text-muted-foreground">必测</span>
                  <span v-else class="ml-1 text-xs text-muted-foreground">可选</span>
                </p>
                <p class="text-xs text-muted-foreground">
                  测项版本 {{ check.check_version }} · 题库 {{ check.sample_bank_version }}
                </p>
              </div>
              <Badge :variant="outcomeCopy(check.outcome).tone">
                <component :is="outcomeCopy(check.outcome).icon" aria-hidden="true" />
                {{ outcomeCopy(check.outcome).text }}
              </Badge>
            </div>

            <div class="space-y-2 p-3">
              <p class="text-sm">{{ describeReason(check.reason).title }}</p>
              <p class="text-xs text-muted-foreground">{{ describeReason(check.reason).detail }}</p>
              <p class="font-mono text-xs text-muted-foreground">{{ check.reason }}</p>

              <dl class="grid grid-cols-2 gap-2 text-xs sm:grid-cols-4">
                <div>
                  <dt class="text-muted-foreground">样本覆盖</dt>
                  <dd class="tabular-nums">
                    {{ formatCoverage(check.statistics.successful, check.statistics.attempted) }}
                  </dd>
                </div>
                <div>
                  <dt class="text-muted-foreground">缓存命中/字段</dt>
                  <dd class="tabular-nums">
                    {{
                      check.statistics.cache_fields_present === 0
                        ? '—'
                        : `${check.statistics.cache_hits} / ${check.statistics.cache_fields_present}`
                    }}
                  </dd>
                </div>
                <div>
                  <dt class="text-muted-foreground">延迟范围</dt>
                  <dd class="tabular-nums">
                    {{
                      check.statistics.minimum_latency_ms === null ||
                      check.statistics.maximum_latency_ms === null
                        ? '—'
                        : `${formatMs(check.statistics.minimum_latency_ms)} – ${formatMs(
                            check.statistics.maximum_latency_ms,
                          )}`
                    }}
                  </dd>
                </div>
                <div>
                  <dt class="text-muted-foreground">观察时长</dt>
                  <dd class="tabular-nums">{{ formatMs(check.statistics.observation_ms) }}</dd>
                </div>
              </dl>

              <div v-if="roundSpeed(check)" class="space-y-1">
                <h4 class="text-xs font-semibold">输出测速</h4>
                <OutputSpeedSummary :speed="roundSpeed(check)" scope-label="本轮" />
              </div>

              <section
                v-for="fp in fingerprintList(check)"
                :key="`fingerprint-${check.kind}`"
                data-testid="fingerprint-evidence"
                aria-labelledby="fingerprint-title"
                class="space-y-2 rounded-md border border-dashed bg-muted/30 p-3"
              >
                <h4 id="fingerprint-title" class="text-xs font-semibold">指纹排名（仅供参考）</h4>
                <p class="text-xs text-muted-foreground" data-testid="fingerprint-caveat">
                  模型验真仍待人工核对，排名不确认真实型号，不授予入库资格；概率不是准确率，也不会改变本轮结果。
                </p>
                <dl class="grid grid-cols-1 gap-2 text-xs sm:grid-cols-2">
                  <div>
                    <dt class="text-muted-foreground">已受审型号</dt>
                    <dd class="font-mono break-all">{{ fp.expectedModel }}</dd>
                  </div>
                  <div>
                    <dt class="text-muted-foreground">排名（1–64，仅排序）</dt>
                    <dd class="tabular-nums">第 {{ fp.rank }} 位</dd>
                  </div>
                  <div>
                    <dt class="text-muted-foreground">分值（距离/排序，非置信度）</dt>
                    <dd class="tabular-nums">{{ formatFingerprintScore(fp.score) }}</dd>
                  </div>
                  <div>
                    <dt class="text-muted-foreground">检测器概率（原始数值，非准确率）</dt>
                    <dd class="tabular-nums">{{ formatFingerprintProbability(fp.probability) }}</dd>
                  </div>
                  <div>
                    <dt class="text-muted-foreground">检测器版本</dt>
                    <dd class="font-mono break-all">{{ fp.detectorVersion }}</dd>
                  </div>
                  <div>
                    <dt class="text-muted-foreground">挑战版本</dt>
                    <dd class="font-mono break-all">{{ fp.challengeVersion }}</dd>
                  </div>
                  <div>
                    <dt class="text-muted-foreground">参考库版本</dt>
                    <dd class="font-mono break-all">{{ fp.referenceVersion }}</dd>
                  </div>
                  <div>
                    <dt class="text-muted-foreground">参考库摘要</dt>
                    <dd class="font-mono break-all">{{ fp.referenceBankSha256 }}</dd>
                  </div>
                  <div class="sm:col-span-2">
                    <dt class="text-muted-foreground">检测器摘要</dt>
                    <dd class="font-mono break-all">{{ fp.referenceDetectorSha256 }}</dd>
                  </div>
                </dl>
                <div>
                  <p class="text-xs text-muted-foreground">实际使用的 3 条样本（对应下方样本明细序号）</p>
                  <ol class="mt-1 space-y-1 text-xs" data-testid="fingerprint-samples">
                    <li v-for="sample in fp.samples" :key="sample.id" class="break-all">
                      <span class="tabular-nums">样本 {{ sample.position }}</span>
                      · <span class="font-mono">{{ sample.id }}</span>
                      · 响应摘要 <span class="font-mono">{{ shortHash(sample.responseSha256) }}</span>
                    </li>
                  </ol>
                </div>
              </section>

              <details v-if="check.samples.length > 0" class="rounded-md border">
                <summary
                  class="cursor-pointer rounded-md px-3 py-2 text-xs font-medium focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                >
                  查看样本明细（{{ check.samples.length }}）
                </summary>
                <div class="overflow-x-auto border-t">
                  <table class="w-full min-w-[52rem] border-collapse text-xs">
                    <thead>
                      <tr class="bg-muted/60 text-left text-muted-foreground">
                        <th scope="col" class="px-2 py-1.5 font-medium">样本</th>
                        <th scope="col" class="px-2 py-1.5 font-medium">结果</th>
                        <th scope="col" class="px-2 py-1.5 font-medium">原因</th>
                        <th scope="col" class="px-2 py-1.5 font-medium">请求</th>
                        <th scope="col" class="px-2 py-1.5 font-medium">HTTP</th>
                        <th scope="col" class="px-2 py-1.5 font-medium">延迟</th>
                        <th scope="col" class="px-2 py-1.5 font-medium">tokens（缓存/提示）</th>
                        <th scope="col" class="px-2 py-1.5 font-medium">测速</th>
                        <th scope="col" class="px-2 py-1.5 font-medium">分数</th>
                        <th scope="col" class="px-2 py-1.5 font-medium">响应摘要</th>
                      </tr>
                    </thead>
                    <tbody>
                      <tr
                        v-for="(sample, index) in check.samples"
                        :key="sample.sample_id"
                        class="border-t"
                      >
                        <td class="px-2 py-1.5 font-mono break-all">{{ sample.sample_id }}</td>
                        <td class="px-2 py-1.5 whitespace-nowrap">
                          {{ outcomeCopy(sample.outcome).text }}
                        </td>
                        <td class="px-2 py-1.5">
                          {{ sampleReason(check, index) }}
                          <span class="block font-mono text-muted-foreground">{{ sample.reason }}</span>
                        </td>
                        <td class="px-2 py-1.5 whitespace-nowrap">
                          {{ sample.request_attempted ? '已发出' : '未发出' }}
                        </td>
                        <td class="px-2 py-1.5 tabular-nums">
                          {{ sample.http_status ?? '—' }}
                        </td>
                        <td class="px-2 py-1.5 tabular-nums">
                          {{ sample.latency_ms === null ? '—' : formatMs(sample.latency_ms) }}
                        </td>
                        <td class="px-2 py-1.5 tabular-nums">
                          {{
                            sample.cached_tokens === null && sample.prompt_tokens === null
                              ? '—'
                              : `${sample.cached_tokens ?? '—'} / ${sample.prompt_tokens ?? '—'}`
                          }}
                        </td>
                        <td class="px-2 py-1.5 tabular-nums" data-testid="sample-speed">
                          <span v-for="(line, lineIndex) in sampleSpeedLines(sample, check.kind)" :key="lineIndex" class="block">
                            {{ line }}
                          </span>
                        </td>
                        <td class="px-2 py-1.5 tabular-nums">{{ sample.score ?? '—' }}</td>
                        <td class="px-2 py-1.5 font-mono">
                          <span :title="sample.response_sha256 ?? undefined">
                            {{ shortHash(sample.response_sha256) }}
                          </span>
                        </td>
                      </tr>
                    </tbody>
                  </table>
                </div>
              </details>
              <p v-else class="text-xs text-muted-foreground">
                这个测项没有样本：可能是未配置、不适用，或在发送前就被阻止。
              </p>
            </div>
          </div>
        </section>

        <section v-if="artifactChecks.length > 0" aria-labelledby="evidence-artifacts" class="space-y-2">
          <h3 id="evidence-artifacts" class="text-sm font-semibold">作品端口</h3>
          <div class="rounded-md border border-dashed p-3">
            <p class="flex items-center gap-2 text-sm font-medium">
              <ImageOff class="size-4 text-muted-foreground" aria-hidden="true" />
              没有可读取的作品证据
            </p>
            <p class="mt-1 text-xs text-muted-foreground">
              Veridrop、绘画和生图只定义受限作品引用（摘要、受限存储引用、媒体类型、规则版本）。
              当前基点没有授权作品端口，因此这里没有内容；页面不会执行 HTML，也不会加载任意外链或 iframe。
            </p>
            <p
              v-for="check in artifactChecks"
              :key="`artifact-${check.kind}`"
              class="mt-2 text-xs text-muted-foreground"
            >
              {{ checkKindLabel(check.kind) }}：{{ describeReason(check.reason).title }}
            </p>
          </div>
        </section>

        <p class="flex items-start gap-1.5 border-t pt-3 text-xs text-muted-foreground">
          <ExternalLink class="mt-0.5 size-3.5 shrink-0" aria-hidden="true" />
          证据只保留脱敏摘要与受限引用；不含密钥、请求头、第三方原始错误或客户原文。
        </p>
      </div>

      <div v-else-if="item" class="min-h-0 flex-1 space-y-4 overflow-y-auto p-4" data-testid="hidden-evidence">
        <Alert variant="warning">
          <EyeOff class="mt-0.5 size-5 shrink-0 text-warning" aria-hidden="true" />
          <div class="grid gap-1">
            <AlertTitle>没有可展示的证据</AlertTitle>
            <AlertDescription>
              服务端没有为这条记录返回来源、快照和证据内容（例如当前账号对该历史版本已不在范围内）。
              界面不会从记录 ID 推断来源，这一轮也不计入趋势或统计。
            </AlertDescription>
          </div>
        </Alert>
        <dl class="grid gap-2 text-sm sm:grid-cols-2">
          <div>
            <dt class="text-xs font-medium text-muted-foreground">记录时间</dt>
            <dd>{{ formatTimestamp(item.recorded_at) }}</dd>
          </div>
          <div>
            <dt class="text-xs font-medium text-muted-foreground">线路</dt>
            <dd class="break-all">
              {{ lineName || item.line_id }}
              <span v-if="lineName" class="block font-mono text-xs text-muted-foreground">{{ item.line_id }}</span>
            </dd>
          </div>
          <div>
            <dt class="text-xs font-medium text-muted-foreground">轮次</dt>
            <dd class="tabular-nums">第 {{ item.round }} 轮</dd>
          </div>
          <div>
            <dt class="text-xs font-medium text-muted-foreground">证据 ID</dt>
            <dd class="font-mono tabular-nums">{{ item.id }} · 任务 {{ item.job_id }}</dd>
          </div>
        </dl>
      </div>
    </DialogContent>
  </Dialog>
</template>
