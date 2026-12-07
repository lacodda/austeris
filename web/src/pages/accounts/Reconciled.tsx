import { useTranslation } from 'react-i18next'
import { useLocale } from 'dowel-ui'
import { AlertTriangle, Check } from 'lucide-react'
import { formatListDay } from '@/lib/dates'
import { sign } from '@/lib/decimal'
import { formatMoney } from '@/lib/money'
import type { Reconciled } from '@/lib/types'
import { cn } from '@/lib/utils'

/**
 * Whether an account's books were checked against its bank, and still agree.
 *
 * Read from the books rather than kept: the mark is shown only while the
 * books' balance on the reconciled day is still what the person read. When an
 * entry recorded late, changed or deleted has moved it, that is what it says -
 * a tick over books nobody checked would be a tick on something else.
 */
export function ReconciledMark({ reconciled, currency, className }: { reconciled?: Reconciled | null; currency: string; className?: string }) {
  const { t } = useTranslation()
  const locale = useLocale()
  if (!reconciled) return <span className={cn('text-dim', className)}>{t('account.notReconciled')}</span>
  const day = formatListDay(reconciled.on, locale)
  if (sign(reconciled.off_by) === 0) {
    return (
      <span className={cn('inline-flex items-center gap-1 text-good', className)}>
        <Check aria-hidden className="size-3.5 shrink-0" />
        {t('account.reconciled', { day })}
      </span>
    )
  }
  return (
    <span className={cn('inline-flex items-center gap-1 text-warn', className)}>
      <AlertTriangle aria-hidden className="size-3.5 shrink-0" />
      {t('account.movedSince', { day, amount: formatMoney(reconciled.off_by, currency, locale, { signDisplay: 'exceptZero' }) })}
    </span>
  )
}
