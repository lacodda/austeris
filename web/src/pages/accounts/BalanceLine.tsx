import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useLocale } from 'dowel-ui'
import { LineChart } from '@/components/ui/line-chart'
import { Segment, SegmentedControl } from '@/components/ui/segmented-control'
import { Skeleton } from '@/components/ui/skeleton'
import { daysBefore } from '@/lib/dashboard'
import { formatDay, today } from '@/lib/dates'
import { useAccountBalances } from '@/lib/ledger'
import type { Account } from '@/lib/types'

/** How far back the line reaches, by the segment that shows it. */
const RANGES = { month: 30, quarter: 91, year: 365 } as const
type Range = keyof typeof RANGES

/**
 * How an account's balance went, day by day: the posted balance at the end of
 * each day, as the accounts list shows it today - so the line ends on the
 * number beside it.
 *
 * It starts where the account's books do. Months of nothing drawn before the
 * account was opened would be a flat line nobody's money ever took.
 */
export function BalanceLine({ account }: { account: Account }) {
  const { t } = useTranslation()
  const locale = useLocale()
  const [range, setRange] = useState<Range>('quarter')
  const to = today()
  const from = daysBefore(to, RANGES[range])
  const balances = useAccountBalances(account.id, from, to)
  const days = balances.data?.account_id === account.id ? balances.data.days : []
  const first = days[0]?.on ?? from

  const compact = new Intl.NumberFormat(locale, { notation: 'compact', maximumFractionDigits: 1 })
  const points = days.map((day, at) => ({ at, value: Number(day.balance) }))

  return (
    <div className="flex flex-col gap-2">
      <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2">
        <h2 className="caption">{t('account.history')}</h2>
        <SegmentedControl aria-label={t('account.range')} value={range} onValueChange={(value) => setRange(value as Range)}>
          <Segment value="month">{t('account.month')}</Segment>
          <Segment value="quarter">{t('account.quarter')}</Segment>
          <Segment value="year">{t('account.year')}</Segment>
        </SegmentedControl>
      </div>
      {days.length >= 2 ? (
        <LineChart
          points={points}
          label={t('account.historyLabel', { name: account.name, from: formatDay(first, locale), to: formatDay(to, locale) })}
          formatTick={(value) => compact.format(value)}
          footer={
            <>
              <span>{formatDay(first, locale)}</span>
              <span>{formatDay(to, locale)}</span>
            </>
          }
        />
      ) : balances.isPending ? (
        // The plot's height and its footer's, kept while it loads: the
        // reconciliations below would otherwise jump down when it arrives.
        <Skeleton className="h-46 w-full" />
      ) : (
        <p className="text-sm text-dim">{t('account.historyComing')}</p>
      )}
    </div>
  )
}
