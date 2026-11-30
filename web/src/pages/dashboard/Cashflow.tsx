import { useTranslation } from 'react-i18next'
import { useLocale } from 'dowel-ui'
import { Money } from '@/components/Money'
import { BarChart, type BarDatum } from '@/components/ui/bar-chart'
import { Panel } from '@/components/ui/panel'
import { useCashflow } from '@/lib/dashboard'
import { formatMoney } from '@/lib/money'
import { negate, sign, sum } from '@/lib/decimal'
import type { Month } from '@/lib/types'

/** A month's short name in a language: `Nov`, `нояб.`. */
function monthName(month: string, locale: string, year = false): string {
  const date = new Date(`${month}-01T00:00:00Z`)
  return new Intl.DateTimeFormat(locale, { month: 'short', ...(year ? { year: 'numeric' } : {}), timeZone: 'UTC' }).format(date)
}

/** Three letters of a month's name, for under a column: twelve of them fit a
 * phone's width, where `нояб.` and `февр.` were cut to `но…` and `фе…`. The
 * column's title says the month whole. */
function monthMark(month: string, locale: string): string {
  return monthName(month, locale).replace('.', '').slice(0, 3)
}

/**
 * Money coming and going, month by month, in one currency: what was spent and
 * what was earned as two rows of columns on one scale, so a month is read by
 * comparing heights rather than by telling two colours apart, and the last
 * months as numbers with their difference signed.
 */
export function Cashflow({ currency }: { currency: string }) {
  const { t } = useTranslation()
  const locale = useLocale()
  const cashflow = useCashflow(currency)
  const months = cashflow.data?.currency === currency ? cashflow.data.months : []
  if (months.length === 0) return null

  // One scale for both rows: two charts each scaled to its own tallest bar
  // would draw a month of 100 earned as tall as a month of 1000 spent.
  const tallest = Math.max(1, ...months.flatMap((month) => [Number(month.converted?.spent ?? 0), Number(month.converted?.earned ?? 0)]))
  const bars = (field: 'spent' | 'earned'): BarDatum[] =>
    months.map((month) => {
      const amount = month.converted?.[field] ?? '0'
      return {
        key: month.month,
        // A month with nothing recorded is a gap, not a column of nothing.
        value: month.amounts.length === 0 ? null : Number(amount),
        label: monthMark(month.month, locale),
        title: `${monthName(month.month, locale, true)}: ${formatMoney(amount, currency, locale)}`,
      }
    })
  const unconverted = [...new Set(months.flatMap((month) => month.converted?.unconverted ?? []))].sort()
  const recent = months.slice(-3).reverse()

  return (
    <Panel className="flex flex-col gap-4 p-4">
      <h2 className="caption">{t('overview.cashflow')}</h2>
      <div className="grid gap-6 md:grid-cols-2">
        <figure className="flex flex-col gap-2">
          <figcaption className="text-sm font-medium text-text">{t('overview.spent')}</figcaption>
          <BarChart size="sm" bars={bars('spent')} max={tallest} label={t('overview.spentByMonth')} />
        </figure>
        <figure className="flex flex-col gap-2">
          <figcaption className="text-sm font-medium text-text">{t('overview.earned')}</figcaption>
          <BarChart size="sm" bars={bars('earned')} max={tallest} label={t('overview.earnedByMonth')} />
        </figure>
      </div>
      <table className="w-full text-sm">
        <thead>
          <tr className="text-left text-xs text-dim">
            <th className="py-1 font-medium">{t('overview.month')}</th>
            <th className="py-1 text-right font-medium">{t('overview.earned')}</th>
            <th className="py-1 text-right font-medium">{t('overview.spent')}</th>
            <th className="py-1 text-right font-medium">{t('overview.left')}</th>
          </tr>
        </thead>
        <tbody className="divide-y divide-line">
          {recent.map((month) => (
            <MonthRow key={month.month} month={month} currency={currency} />
          ))}
        </tbody>
      </table>
      {unconverted.length ? <p className="text-sm text-warn">{t('accounts.unconverted', { currencies: unconverted.join(', ') })}</p> : null}
    </Panel>
  )
}

function MonthRow({ month, currency }: { month: Month; currency: string }) {
  const locale = useLocale()
  const earned = month.converted?.earned ?? '0'
  const spent = month.converted?.spent ?? '0'
  const left = sum([earned, negate(spent)])
  return (
    <tr>
      <td className="py-1.5 text-text">{monthName(month.month, locale, true)}</td>
      <td className="py-1.5 text-right">
        <Money amount={earned} currency={currency} />
      </td>
      <td className="py-1.5 text-right">
        <Money amount={spent} currency={currency} />
      </td>
      {/* Signed, so a month that spent more than it earned says so in its
          figure, not only in a colour. */}
      <td className={`py-1.5 text-right font-medium ${sign(left) < 0 ? 'text-bad' : 'text-text'}`}>
        <Money amount={left} currency={currency} signDisplay="exceptZero" />
      </td>
    </tr>
  )
}
