import { clsx, type ClassValue } from 'clsx'
import { twMerge } from 'tailwind-merge'

// shadcn-vue 约定的类名合并：先按条件拼接，再让后写的 Tailwind 类覆盖先写的。
export function cn(...inputs: ClassValue[]) {
  return twMerge(clsx(inputs))
}
