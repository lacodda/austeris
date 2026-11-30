import { useTranslation } from 'react-i18next'
import { useLocale } from 'dowel-ui'
import { Money } from '@/components/Money'
import { Panel } from '@/components/ui/panel'
import { StatRow, StatTile } from '@/components/ui/stat-tile'
import { daysBefore, flowOf, useTotals } from '@/lib/dashboard'
import { formatDay } from '@/lib/dates'
import { negate, sign, sum } from '@/lib/decimal'
import type { Since, Worth } from '@/lib/types'

/**
 * What changed since the last day the person looked: what came in, what went
 * out, and how far what they are worth moved - prices and rates included,
 * which is the part a list of entries does not show.
 */
export function SincePanel({ since, worth }: { since: Since; worth: Worth }) {
  const { t } = useTranslation()
  const locale = useLocale()
  // From the day after the visit: that day's own money was there to see.
  const from = daysBefore(since.visit, -1)
  const totals = useTotals('category', from, worth.on, worth.currency)
  const flow = flowOf(totals.data)
  const moved = sum([worth.net, negate(since.worth.net)])

  return (
    <Panel className="flex flex-col gap-3 p-4">
      <h2 className="caption">{t('overview.since', { date: formatDay(since.visit, locale) })}</h2>
      <StatRow>
        <StatTile
          label={t('overview.moved')}
          value={<Money amount={moved} currency={worth.currency} signDisplay="exceptZero" />}
        />
        {from <= worth.on ? (
          <>
            <StatTile label={t('overview.cameIn')} value={totals.data ? <Money amount={flow.earned} currency={worth.currency} /> : '…'} />
            <StatTile label={t('overview.wentOut')} value={totals.data ? <Money amount={flow.spent} currency={worth.currency} /> : '…'} />
          </>
        ) : null}
      </StatRow>
      {sign(moved) !== 0 && totals.data ? <p className="text-sm text-dim">{t('overview.movedHelp')}</p> : null}
      {flow.unconverted.length ? <p className="text-sm text-warn">{t('accounts.unconverted', { currencies: flow.unconverted.join(', ') })}</p> : null}
    </Panel>
  )
}
