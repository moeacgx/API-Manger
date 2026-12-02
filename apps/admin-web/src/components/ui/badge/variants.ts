import { cva, type VariantProps } from 'class-variance-authority'

// 徽标始终带文字，颜色只是辅助：不依赖颜色也能读出状态。
export const badgeVariants = cva(
  'inline-flex items-center gap-1.5 rounded-md border px-2.5 py-1 text-sm font-medium [&_svg]:size-4 [&_svg]:shrink-0',
  {
    variants: {
      variant: {
        neutral: 'border-border bg-muted text-foreground',
        success: 'border-success/40 bg-success-soft text-success',
        warning: 'border-warning/40 bg-warning-soft text-warning',
        danger: 'border-danger/40 bg-danger-soft text-danger',
      },
    },
    defaultVariants: { variant: 'neutral' },
  },
)

export type BadgeVariants = VariantProps<typeof badgeVariants>
