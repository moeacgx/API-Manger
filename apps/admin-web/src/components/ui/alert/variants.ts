import { cva, type VariantProps } from 'class-variance-authority'

export const alertVariants = cva('relative flex w-full gap-3 rounded-md border p-4 text-sm', {
  variants: {
    variant: {
      default: 'border-border bg-card text-card-foreground',
      warning: 'border-warning/40 bg-warning-soft text-foreground',
      destructive: 'border-danger/40 bg-danger-soft text-foreground',
    },
  },
  defaultVariants: { variant: 'default' },
})

export type AlertVariants = VariantProps<typeof alertVariants>
