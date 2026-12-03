<script setup lang="ts">
import { computed } from 'vue'
import {
  Download,
  Hourglass,
  LoaderCircle,
  Paperclip,
  ShieldAlert,
  TriangleAlert,
} from '@lucide/vue'
import type { ArtifactItem, QualityJob } from '@/api/quality'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import type { ArtifactState } from '@/composables/useQuality'
import { formatTimestamp } from '@/lib/catalog-format'
import { describeQualityError, isQualityRetryable } from '@/lib/quality-error'
import {
  ARTIFACT_REVIEW_CRITERIA,
  artifactCategoryCopy,
  artifactStateCopy,
  describeRejectedArtifact,
  formatDimensions,
} from '@/lib/quality-format'

// 任务作品（Veridrop 之外的 HTML 绘画 / 生图）：
// - 只展示服务端白名单元数据；正文只能作为不透明附件经同源授权下载。
// - 不内嵌、不渲染、不加载外链，也没有 iframe 或预览。
// - “待人工复核”只表示还没有复核结论；后端没有评分合同，这里不提供任何评分/通过操作，
//   也不会把作品变成已通过或可入库。

const props = defineProps<{
  job: QualityJob
  state: ArtifactState | null
}>()

const emit = defineEmits<{
  load: [jobId: string]
  download: [item: ArtifactItem]
}>()

const hasSnapshot = computed(() => props.job.snapshot !== null)
const phase = computed(() => props.state?.phase ?? 'idle')
const items = computed(() => props.state?.list?.items ?? [])
const rejected = computed(() => props.state?.list?.rejected ?? [])

function loadError() {
  return describeQualityError(props.state?.error)
}

function downloadErrorFor(item: ArtifactItem) {
  const failure = props.state?.downloadError
  return failure && failure.reference === item.reference
    ? describeQualityError(failure.error)
    : null
}

function wasSaved(item: ArtifactItem): boolean {
  return item.reference !== null && (props.state?.saved ?? []).includes(item.reference)
}

function downloadBusy(item: ArtifactItem): boolean {
  return item.reference !== null && props.state?.downloading === item.reference
}

function anyBusy(): boolean {
  return Boolean(props.state?.downloading)
}

function titleId(item: ArtifactItem): string {
  return `artifact-${props.job.id}-${item.round}-${item.sample_id}`
}
</script>

<template>
  <section
    class="space-y-3 rounded-md border bg-card p-3"
    :aria-labelledby="`artifacts-${job.id}`"
    data-testid="job-artifacts"
  >
    <div class="flex flex-wrap items-center justify-between gap-2">
      <h4 :id="`artifacts-${job.id}`" class="flex items-center gap-1.5 text-sm font-semibold">
        <Paperclip class="size-4" aria-hidden="true" />
        受限作品
      </h4>
      <Button
        v-if="hasSnapshot"
        variant="outline"
        size="sm"
        :disabled="phase === 'loading'"
        @click="emit('load', job.id)"
      >
        {{ phase === 'idle' ? '查看作品' : '重新读取' }}
      </Button>
    </div>

    <p class="text-xs leading-relaxed text-muted-foreground">
      HTML 绘画与生图的作品正文只作为不透明附件保存。页面不会渲染、内嵌或打开它们，也不会把它们当站外链接；
      需要查看时只能经同源授权下载，再在受控环境里人工复核。
    </p>

    <p
      v-if="!hasSnapshot"
      class="rounded-md border border-dashed p-3 text-xs text-muted-foreground"
    >
      回执里没有任务快照，服务端不会为这个任务提供作品，界面不发起读取。
    </p>

    <p
      v-else-if="phase === 'idle'"
      class="rounded-md border border-dashed p-3 text-xs text-muted-foreground"
    >
      尚未读取。只有计划里选了 HTML 绘画或生图并且已有存储策略时才会有作品；没有数据是正常的。
    </p>

    <div
      v-else-if="phase === 'loading'"
      role="status"
      class="flex items-center gap-2 text-sm text-muted-foreground"
    >
      <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
      正在读取作品清单…
    </div>

    <Alert v-else-if="phase === 'error'" variant="destructive">
      <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
      <div class="grid gap-1">
        <AlertTitle>{{ loadError().title }}</AlertTitle>
        <AlertDescription>
          {{ loadError().detail }}
          <span class="mt-1 block text-xs text-muted-foreground">
            任务已取消、方案已改版、授权被撤回或登记变化后，服务端不再提供旧作品。
          </span>
        </AlertDescription>
        <div v-if="isQualityRetryable(state?.error)" class="mt-2">
          <Button variant="outline" size="sm" @click="emit('load', job.id)">重试</Button>
        </div>
      </div>
    </Alert>

    <template v-else>
      <p
        v-if="items.length === 0 && rejected.length === 0"
        class="rounded-md border border-dashed p-3 text-sm"
        data-testid="artifacts-empty"
      >
        这个任务没有作品。可能计划没有选 HTML 绘画或生图、作品存储未开启，或本轮在产出作品前就结束；
        这不代表通过，也不是失败。
      </p>

      <ul v-else class="space-y-3">
        <li
          v-for="item in items"
          :key="`${item.round}-${item.sample_id}`"
          class="rounded-md border p-3"
          data-testid="artifact-item"
        >
          <div class="flex flex-wrap items-start justify-between gap-2">
            <div class="min-w-0">
              <p :id="titleId(item)" class="flex items-center gap-1.5 text-sm font-medium">
                <component
                  :is="artifactCategoryCopy(item.category).icon"
                  class="size-4 shrink-0"
                  aria-hidden="true"
                />
                {{ artifactCategoryCopy(item.category).text }}
                <span class="font-normal text-muted-foreground">
                  · 第 {{ item.round }} 轮 · 样本 {{ item.sample_index }}
                </span>
              </p>
              <p class="mt-0.5 font-mono text-xs break-all text-muted-foreground">
                {{ item.sample_id }}
              </p>
            </div>
            <Badge :variant="artifactStateCopy(item.state).tone">
              <component :is="artifactStateCopy(item.state).icon" aria-hidden="true" />
              {{ artifactStateCopy(item.state).text }}
            </Badge>
          </div>

          <dl class="mt-2 grid gap-1 text-xs sm:grid-cols-2">
            <div>
              <dt class="text-muted-foreground">保留至</dt>
              <dd>{{ formatTimestamp(item.expires_at) }}</dd>
            </div>
            <template v-if="item.state === 'manual_review_required'">
              <div>
                <dt class="text-muted-foreground">媒体类型 / 尺寸</dt>
                <dd class="tabular-nums">
                  {{ item.media_type }} · {{ formatDimensions(item.width, item.height) }}
                </dd>
              </div>
              <div>
                <dt class="text-muted-foreground">复核规则版本</dt>
                <dd class="font-mono">{{ item.rule_version ?? '—' }}</dd>
              </div>
              <div>
                <dt class="text-muted-foreground">题库 / 测项版本</dt>
                <dd class="font-mono">
                  {{ item.sample_bank_version ?? '—' }} / {{ item.check_version ?? '—' }}
                </dd>
              </div>
              <div class="sm:col-span-2">
                <dt class="text-muted-foreground">SHA-256（可核对下载文件）</dt>
                <dd class="font-mono break-all">{{ item.sha256 }}</dd>
              </div>
            </template>
          </dl>

          <p v-if="item.state === 'unavailable'" class="mt-2 text-xs text-muted-foreground">
            服务端已预留这份作品的位置，但还没有存储正文；没有摘要和引用可核对。
          </p>
          <p v-else-if="item.state === 'expired'" class="mt-2 text-xs text-muted-foreground">
            保留期已过，正文已被擦除，不能再下载；服务端只保留这条短状态。
          </p>

          <div v-if="item.state === 'manual_review_required'" class="mt-3 space-y-2">
            <p class="text-xs text-muted-foreground">
              复核判据（{{ item.rule_version ?? '规则版本未返回' }}）：
              {{ ARTIFACT_REVIEW_CRITERIA.join('、') }}。四项都尚无结论。
            </p>
            <div class="flex flex-wrap items-center gap-2">
              <Button
                variant="outline"
                size="sm"
                :disabled="anyBusy()"
                :aria-describedby="titleId(item)"
                @click="emit('download', item)"
              >
                <component
                  :is="downloadBusy(item) ? LoaderCircle : Download"
                  :class="downloadBusy(item) ? 'animate-spin motion-reduce:animate-none' : ''"
                  aria-hidden="true"
                />
                {{ downloadBusy(item) ? '下载中…' : `下载${artifactCategoryCopy(item.category).fileHint}` }}
              </Button>
              <span v-if="wasSaved(item)" class="inline-flex items-center gap-1 text-xs text-muted-foreground" role="status">
                <Hourglass class="size-3.5" aria-hidden="true" />
                已交给浏览器下载；仍待人工复核。
              </span>
            </div>
            <p
              v-if="downloadErrorFor(item)"
              class="text-xs text-danger"
              role="alert"
            >
              {{ downloadErrorFor(item)!.title }}：{{ downloadErrorFor(item)!.detail }}
            </p>
          </div>
        </li>
      </ul>

      <ul v-if="rejected.length > 0" class="space-y-1" data-testid="artifact-rejected">
        <li
          v-for="(entry, index) in rejected"
          :key="`${entry.round}-${entry.sample_id}-${index}`"
          class="flex items-start gap-1.5 rounded-md border border-danger/40 bg-danger-soft p-2 text-xs"
        >
          <ShieldAlert class="mt-0.5 size-4 shrink-0 text-danger" aria-hidden="true" />
          <span>
            <template v-if="entry.round !== null">第 {{ entry.round }} 轮 · </template>
            {{ describeRejectedArtifact(entry.reason) }}
          </span>
        </li>
      </ul>

      <p class="text-xs text-muted-foreground">
        没有受信的服务端评分合同，所以这里没有评分、通过或入库的操作；作品状态不会变成“已通过”或“可入库”。
        下载得到的文件是不透明附件，请勿在已登录的管理会话里直接打开 HTML。
      </p>
    </template>
  </section>
</template>
