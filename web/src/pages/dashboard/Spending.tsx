import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useLocale } from 'dowel-ui'
import { Money } from '@/components/Money'
import { Panel } from '@/components/ui/panel'
import { Segment, SegmentedControl } from '@/components/ui/segmented-control'
import { monthEnd, monthStart, spentByRoot, spentByTag, useTotals, type Share } from '@/lib/dashboard'
import { today } from '@/lib/dates'
import { sum } from '@/lib/decimal'
import { useCategories } from '@/lib/ledger'

type Period = 'month' | 'previous' | 'year'
type By = 'category' | 'tag'

/** How many rows are named before the rest are added up as one. */
const NAMED = 7

/**
 * Where the money went, in one currency: by category - each at the level a
 * person budgets at, a child's money under its root - or by tag, for a month,
 * the one before, or a year.
 */
export function Spending({ currency }: { currency: string }) {
  const { t } = useTranslation()
  const locale = useLocale()
  const [period, setPeriod] = useState<Period>('month')
  const [by, setBy] = useState<By>('category')
  const now = today()
  const [from, to] =
    period === 'month' ? [monthStart(now), now] : period === 'previous' ? [monthStart(now, 1), monthEnd(monthStart(now, 1))] : [monthStart(now, 11), now]
  const totals = useTotals(by, from, to, currency)
  const categories = useCategories()
  const shares = by === 'category' ? spentByRoot(totals.data, categories.data) : spentByTag(totals.data)
  const total = sum(shares.map((share) => share.amount))
  const named = shares.slice(0, NAMED)
  const rest = shares.slice(NAMED)
  const rows: Share[] = rest.length ? [...named, { key: 'rest', name: t('overview.rest', { count: rest.length }), amount: sum(rest.map((share) => share.amount)) }] : named
  const percent = new Intl.NumberFormat(locale, { style: 'percent', maximumFractionDigits: 0 })
  const unconverted = [...new Set((totals.data?.groups ?? []).flatMap((group) => group.converted?.unconverted ?? []))].sort()

  return (
    <Panel className="flex flex-col gap-3 p-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="caption">{t('overview.spending')}</h2>
        <div className="flex flex-wrap gap-2">
          <SegmentedControl aria-label={t('overview.period')} value={period} onValueChange={(value) => setPeriod(value as Period)}>
            <Segment value="month">{t('overview.thisMonth')}</Segment>
            <Segment value="previous">{t('overview.lastMonth')}</Segment>
            <Segment value="year">{t('overview.twelveMonths')}</Segment>
          </SegmentedControl>
          <SegmentedControl aria-label={t('overview.by')} value={by} onValueChange={(value) => setBy(value as By)}>
            <Segment value="category">{t('overview.byCategory')}</Segment>
            <Segment value="tag">{t('overview.byTag')}</Segment>
          </SegmentedControl>
        </div>
      </div>
      {totals.data && rows.length === 0 ? <p className="text-sm text-dim">{t('overview.nothingSpent')}</p> : null}
      {rows.length > 0 ? (
        <ul className="flex flex-col gap-2">
          {rows.map((share) => {
            const part = Number(total) > 0 ? Number(share.amount) / Number(total) : 0
            return (
              <li key={share.key} className="flex flex-col gap-1">
                <div className="flex items-baseline justify-between gap-3 text-sm">
                  <span className="min-w-0 truncate text-text">{share.name ?? (by === 'category' ? t('overview.unsorted') : t('overview.untagged'))}</span>
                  <span className="flex shrink-0 items-baseline gap-2">
                    <Money amount={share.amount} currency={currency} />
                    <span className="w-10 text-right text-xs text-dim tabular-nums">{percent.format(part)}</span>
                  </span>
                </div>
                {/* The share as a length - read with the percentage beside it,
                    never by colour. */}
                <div className="h-1.5 w-full rounded-full bg-soft" aria-hidden>
                  <div className="h-full rounded-full bg-accent" style={{ width: `${Math.max(part * 100, 1)}%` }} />
                </div>
              </li>
            )
          })}
        </ul>
      ) : null}
      {by === 'tag' && rows.length > 0 ? <p className="text-xs text-dim">{t('overview.tagsOverlap')}</p> : null}
      {unconverted.length ? <p className="text-sm text-warn">{t('accounts.unconverted', { currencies: unconverted.join(', ') })}</p> : null}
    </Panel>
  )
}
