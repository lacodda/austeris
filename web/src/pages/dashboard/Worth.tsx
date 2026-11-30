import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useLocale } from 'dowel-ui'
import { AlertTriangle } from 'lucide-react'
import { Money } from '@/components/Money'
import { LineChart } from '@/components/ui/line-chart'
import { Panel } from '@/components/ui/panel'
import { Segment, SegmentedControl } from '@/components/ui/segmented-control'
import { StatRow, StatTile } from '@/components/ui/stat-tile'
import { daysBefore, useWorthHistory } from '@/lib/dashboard'
import { formatDay } from '@/lib/dates'
import { negate, sign, sum } from '@/lib/decimal'
import type { Worth } from '@/lib/types'

/** How far back the line reaches, by the segment that shows it. */
const RANGES = { quarter: 92, year: 366 } as const
type Range = keyof typeof RANGES

/** The day a month back is compared with: thirty days, a month in any month. */
const MONTH_AGO = 30

/**
 * What the person is worth now, what that is made of, and how it moved: the
 * figure, the month's change beside it, and the line of every day behind it.
 */
export function WorthPanel({ worth }: { worth: Worth }) {
  const { t } = useTranslation()
  const locale = useLocale()
  const [range, setRange] = useState<Range>('quarter')
  const from = daysBefore(worth.on, RANGES[range])
  const history = useWorthHistory(from)
  const days = history.data?.currency === worth.currency ? history.data.days : []

  const monthAgo = days.find((day) => day.on === daysBefore(worth.on, MONTH_AGO))
  const change = monthAgo ? sum([worth.net, negate(monthAgo.net)]) : undefined
  const owes = sign(worth.net) < 0

  // The line is the days as they were kept, today's figure last: a day not
  // kept is a gap, not a straight line across it.
  const byDay = new Map(days.map((day) => [day.on, day]))
  byDay.set(worth.on, worth)
  const points = []
  for (let back = RANGES[range]; back >= 0; back -= 1) {
    const on = daysBefore(worth.on, back)
    const day = byDay.get(on)
    points.push({ at: RANGES[range] - back, value: day ? Number(day.net) : null })
  }
  const compact = new Intl.NumberFormat(locale, { notation: 'compact', maximumFractionDigits: 1 })
  // A day that left money out for want of a rate is drawn lower than it was;
  // said under the line rather than hidden, so a dip is not read as a loss.
  const shown = days.filter((day) => day.on >= from)
  const partial = shown.filter((day) => day.left_out?.length)
  const partialItems = [...new Set(partial.flatMap((day) => day.left_out ?? []))].sort()

  return (
    <Panel className="flex flex-col gap-4 p-4">
      <StatRow>
        <StatTile
          size="lg"
          label={t('overview.net')}
          value={<Money amount={worth.net} currency={worth.currency} />}
          {...(owes ? { tone: 'bad' as const, icon: <AlertTriangle className="size-5" /> } : { tone: 'default' as const })}
          delta={
            change !== undefined ? (
              <>
                <Money amount={change} currency={worth.currency} signDisplay="exceptZero" /> {t('overview.sinceMonthAgo')}
              </>
            ) : undefined
          }
          deltaTone={change === undefined ? undefined : sign(change) < 0 ? 'bad' : sign(change) > 0 ? 'good' : 'default'}
        />
        <StatTile label={t('overview.assets')} value={<Money amount={worth.assets} currency={worth.currency} />} />
        <StatTile label={t('overview.liabilities')} value={<Money amount={worth.liabilities} currency={worth.currency} />} />
      </StatRow>
      {worth.left_out?.length ? (
        <p className="text-sm text-warn">
          <AlertTriangle className="mr-1 inline size-4 align-text-bottom" aria-hidden />
          {t('overview.leftOut', { items: worth.left_out.map((item) => (item === 'portfolio' ? t('overview.portfolioDown') : item)).join(', ') })}
        </p>
      ) : null}
      {worth.stale ? <p className="text-sm text-dim">{t('overview.stale')}</p> : null}
      <div className="flex flex-col gap-2">
        <div className="flex items-center justify-between gap-3">
          <h2 className="caption">{t('overview.history')}</h2>
          <SegmentedControl aria-label={t('overview.range')} value={range} onValueChange={(value) => setRange(value as Range)}>
            <Segment value="quarter">{t('overview.quarter')}</Segment>
            <Segment value="year">{t('overview.year')}</Segment>
          </SegmentedControl>
        </div>
        <LineChart
          size="sm"
          points={points}
          label={t('overview.historyLabel', { from: formatDay(from, locale), to: formatDay(worth.on, locale) })}
          formatTick={(value) => compact.format(value)}
          footer={
            <>
              <span>{formatDay(from, locale)}</span>
              <span>{formatDay(worth.on, locale)}</span>
            </>
          }
        />
        {days.length < 2 && !history.isPending ? <p className="text-sm text-dim">{t('overview.historyComing')}</p> : null}
        {partial.length > 0 ? (
          <p className="text-sm text-dim">
            {t('overview.partialDays', {
              count: partial.length,
              items: partialItems.map((item) => (item === 'portfolio' ? t('overview.portfolioDown') : item)).join(', '),
            })}
          </p>
        ) : null}
      </div>
    </Panel>
  )
}
