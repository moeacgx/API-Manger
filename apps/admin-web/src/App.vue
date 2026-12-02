<script setup lang="ts">
import AppShell from '@/components/shell/AppShell.vue'
import ReadinessPanel from '@/components/shell/ReadinessPanel.vue'
import { useReadiness } from '@/composables/useReadiness'

const { state, check } = useReadiness()
</script>

<template>
  <AppShell>
    <ReadinessPanel :view="state" @retry="check" />
  </AppShell>
</template>
