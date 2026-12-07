import { useTranslation } from 'react-i18next'
import { useLocale } from 'dowel-ui'
import { Button } from '@/components/ui/button'
import { addDays } from '@/components/ui/calendar-math'
import { formatDay, today } from '@/lib/dates'
import { useGaps } from '@/lib/ledger'
import type { IsoDate } from '@/lib/types'

/** How many days back the screen looks for days with nothing recorded. */
const WEEK = 7

/**
 * The days of the past week with nothing recorded at all - "nothing on
 * Tuesday" is most often a Tuesday nobody wrote down - each a press away from
 * being the day the next line is recorded on.
 *
 * Today is left out: it is not over. Nothing shows when the week is whole.
 */
export function Gaps({ day, onPick }: { day: IsoDate; onPick: (day: IsoDate) => void }) {
  const { t } = useTranslation()
  const locale = useLocale()
  const yesterday = addDays(today(), -1)
  const gaps = useGaps(addDays(yesterday, -(WEEK - 1)), yesterday)
  const days = gaps.data?.days ?? []
  if (days.length === 0) return null

  return (
    <div className="flex flex-wrap items-center gap-2" role="group" aria-labelledby="record-gaps">
      <span id="record-gaps" className="text-sm text-dim">
        {t('record.gaps')}
      </span>
      {days.map((each) => (
        <Button key={each} size="xs" variant={each === day ? 'soft' : 'ghost'} aria-pressed={each === day} onClick={() => onPick(each)}>
          {formatDay(each, locale, { weekday: 'short', year: undefined })}
        </Button>
      ))}
    </div>
  )
}
