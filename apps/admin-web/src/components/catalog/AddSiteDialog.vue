<script setup lang="ts">
import { ref, watch } from 'vue'
import { LoaderCircle, Plus, TriangleAlert } from '@lucide/vue'
import type { CreateSiteInput } from '@/api/catalog'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Dialog, DialogClose, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'

const props = defineProps<{
  open: boolean
  submitting?: boolean
  errorText?: string | null
}>()

const emit = defineEmits<{
  'update:open': [open: boolean]
  submit: [input: CreateSiteInput]
}>()

const name = ref('')
const entryUrl = ref('')
const fieldErrors = ref<{ name?: string; entryUrl?: string }>({})

watch(
  () => props.open,
  (open) => {
    if (!open) {
      name.value = ''
      entryUrl.value = ''
      fieldErrors.value = {}
    }
  },
)

function validate(): CreateSiteInput | null {
  const errors: { name?: string; entryUrl?: string } = {}
  const cleanName = name.value.trim()
  const cleanUrl = entryUrl.value.trim()

  if (!cleanName) errors.name = '填写站点名称。'

  if (!cleanUrl) {
    errors.entryUrl = '填写站点入口地址。'
  } else {
    try {
      const parsed = new URL(cleanUrl)
      if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
        errors.entryUrl = '入口地址只能是 http 或 https。'
      }
    } catch {
      errors.entryUrl = '入口地址需要是完整的 URL，例如 https://example.com。'
    }
  }

  fieldErrors.value = errors
  if (errors.name || errors.entryUrl) return null
  return { name: cleanName, entry_url: cleanUrl }
}

function submit() {
  if (props.submitting) return
  const input = validate()
  if (input) emit('submit', input)
}
</script>

<template>
  <Dialog :open="open" @update:open="(value) => emit('update:open', value)">
    <DialogContent>
      <form class="space-y-4 p-5" @submit.prevent="submit">
        <div>
          <DialogTitle>添加站点</DialogTitle>
          <DialogDescription>
            添加后进入「已收录」。同一入口重复添加会返回原收录记录，不改已维护字段；收录本身不授权、不上架。
          </DialogDescription>
        </div>

        <Alert v-if="errorText" variant="destructive">
          <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
          <AlertDescription>{{ errorText }}</AlertDescription>
        </Alert>

        <div class="space-y-1.5">
          <Label for="add-site-name">站点名称</Label>
          <Input
            id="add-site-name"
            v-model="name"
            autocomplete="off"
            placeholder="例如 DragonAPI"
            :aria-invalid="fieldErrors.name ? 'true' : undefined"
            :aria-describedby="fieldErrors.name ? 'add-site-name-error' : undefined"
          />
          <p v-if="fieldErrors.name" id="add-site-name-error" class="text-sm text-danger">
            {{ fieldErrors.name }}
          </p>
        </div>

        <div class="space-y-1.5">
          <Label for="add-site-url">入口地址</Label>
          <Input
            id="add-site-url"
            v-model="entryUrl"
            type="url"
            inputmode="url"
            autocomplete="off"
            placeholder="https://example.com"
            :aria-invalid="fieldErrors.entryUrl ? 'true' : undefined"
            :aria-describedby="fieldErrors.entryUrl ? 'add-site-url-error' : undefined"
          />
          <p v-if="fieldErrors.entryUrl" id="add-site-url-error" class="text-sm text-danger">
            {{ fieldErrors.entryUrl }}
          </p>
        </div>

        <div class="flex flex-wrap justify-end gap-2">
          <DialogClose as-child>
            <Button type="button" variant="ghost" :disabled="submitting">取消</Button>
          </DialogClose>
          <Button type="submit" :disabled="submitting">
            <LoaderCircle
              v-if="submitting"
              class="size-4 animate-spin motion-reduce:animate-none"
              aria-hidden="true"
            />
            <Plus v-else aria-hidden="true" />
            {{ submitting ? '添加中' : '添加站点' }}
          </Button>
        </div>
      </form>
    </DialogContent>
  </Dialog>
</template>
