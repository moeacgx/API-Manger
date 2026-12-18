import { inject, type InjectionKey, type Ref } from 'vue'

export const catalogRuleLabelsKey: InjectionKey<Readonly<Ref<Record<string, string>>>> = Symbol('catalog-rule-labels')

const builtinNames: Record<string, string> = {
  codex: 'Codex',
  claude: 'Claude',
  deepseek: 'DeepSeek',
  other: '其他',
}

/** 内部关联标识始终留在数据层，界面优先使用已读取的名称。 */
export function useCatalogRuleLabel() {
  const labels = inject(catalogRuleLabelsKey, undefined)
  return (key: string | null | undefined, fallback = '自定义范围'): string =>
    key ? labels?.value[key] ?? builtinNames[key] ?? fallback : '待判断'
}
