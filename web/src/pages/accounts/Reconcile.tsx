import { useState, type FormEvent } from 'react'
import { useMutation } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { useLocale } from 'dowel-ui'
import { AmountInput } from '@/components/AmountInput'
import { Money } from '@/components/Money'
import { Alert } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { addDays } from '@/components/ui/calendar-math'
import { DatePicker } from '@/components/ui/date-picker'
import { Dialog, DialogActions, DialogBody, DialogClose, DialogHeader, DialogPopup, DialogTitle } from '@/components/ui/dialog'
import { Field } from '@/components/ui/field'
import { useToastManager } from '@/components/ui/toast'
import { api } from '@/lib/api'
import { formatDay, today } from '@/lib/dates'
import { negate, parseAmount, sign, sum } from '@/lib/decimal'
import { formatMoney } from '@/lib/money'
import { useAccountBalances, useBooksChanged, useGaps } from '@/lib/ledger'
import { problem } from '@/lib/problem'
import type { Account, Balance, IsoDate } from '@/lib/types'

/** How far back the days with nothing recorded are looked for: since the last
 * reconciliation, but no more than a month - older gaps are not where this
 * week's difference is. */
const GAPS_AT_MOST = 30
/** How far back they are looked for when the account was never reconciled. */
const GAPS_FIRST_TIME = 6

/** The later of two days. */
const later = (a: IsoDate, b: IsoDate) => (a > b ? a : b)

/**
 * Bringing the books in line with the bank: the balance it shows, the day it
 * was read, and - before anything is posted - what the books say that day,
 * how far apart the two are, and the days nothing was recorded on, which is
 * where a difference most often comes from.
 */
export function Reconcile({ account, balance, lastOn }: { account: Account; balance: Balance | undefined; lastOn: IsoDate | undefined }) {
  const { t } = useTranslation()
  const locale = useLocale()
  const toasts = useToastManager()
  const changed = useBooksChanged()
  const now = today()
  const [open, setOpen] = useState(false)
  const [text, setText] = useState('')
  const [day, setDay] = useState(now)
  const [error, setError] = useState<string | null>(null)

  const books = useAccountBalances(account.id, day, day, open)
  const booksSay = books.data?.days.find((each) => each.on === day)?.balance
  const typed = text.trim() === '' ? undefined : parseAmount(text, locale, account.currency)
  const difference = typed && booksSay !== undefined ? sum([typed, negate(booksSay)]) : undefined

  // Today is not over, so the days looked at end yesterday.
  const gapsTo = day === now ? addDays(now, -1) : day
  const gapsFrom = later(lastOn ? addDays(lastOn, 1) : addDays(gapsTo, -GAPS_FIRST_TIME), addDays(gapsTo, -GAPS_AT_MOST))
  const gaps = useGaps(gapsFrom, gapsTo, open)
  const empty = gaps.data?.days ?? []

  const held = balance !== undefined && balance.available !== balance.amount

  const reconcile = useMutation({
    mutationFn: (amount: string) => api.reconcile(account.id, amount, day),
    onSuccess: (done) => {
      void changed()
      toasts.add({
        type: 'success',
        title:
          sign(done.difference) === 0
            ? t('reconcile.agreed', { name: account.name })
            : t('reconcile.posted', {
                name: account.name,
                amount: formatMoney(done.difference, account.currency, locale, { signDisplay: 'exceptZero' }),
              }),
      })
      setOpen(false)
      setText('')
      setDay(today())
    },
    onError: (failure: Error) => setError(problem(failure, t)),
  })

  function submit(event: FormEvent) {
    event.preventDefault()
    setError(null)
    if (!typed) {
      setError(t('form.notAnAmount'))
      return
    }
    reconcile.mutate(typed)
  }

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        setOpen(next)
        if (!next) setError(null)
      }}
    >
      <Button variant="primary" onClick={() => setOpen(true)}>
        {t('reconcile.action')}
      </Button>
      <DialogPopup>
        <form onSubmit={submit} className="contents">
          <DialogHeader>
            <DialogTitle>{t('reconcile.title', { name: account.name })}</DialogTitle>
          </DialogHeader>
          <DialogBody className="flex flex-col gap-4">
            <Field
              label={t('reconcile.balance', { currency: account.currency })}
              help={held ? t('reconcile.balanceHelpHeld') : t('reconcile.balanceHelp')}
              required
            >
              <AmountInput
                required
                autoFocus
                value={text}
                onChange={(event) => setText(event.target.value)}
                placeholder={booksSay === undefined ? undefined : formatMoney(booksSay, account.currency, locale)}
              />
            </Field>
            <Field label={t('reconcile.day')}>
              <DatePicker
                value={day}
                onValueChange={setDay}
                max={now}
                placeholder={t('reconcile.day')}
                previousMonthLabel={t('calendar.previous')}
                nextMonthLabel={t('calendar.next')}
              />
            </Field>
            <div className="flex flex-col gap-1 text-sm" aria-live="polite">
              {booksSay !== undefined ? (
                <span className="text-dim">
                  {t('reconcile.booksSay', { day: formatDay(day, locale) })}{' '}
                  <Money amount={booksSay} currency={account.currency} className="text-text" />
                </span>
              ) : null}
              {difference !== undefined ? (
                sign(difference) === 0 ? (
                  <span className="text-good">{t('reconcile.willAgree')}</span>
                ) : (
                  <span className="text-warn">
                    {t('reconcile.willPost')} <Money amount={difference} currency={account.currency} signDisplay="exceptZero" />
                  </span>
                )
              ) : null}
            </div>
            {empty.length > 0 ? (
              <p className="text-sm text-dim">
                {t('reconcile.gaps', {
                  days: empty.map((each) => formatDay(each, locale, { weekday: 'short', year: undefined })).join(', '),
                })}
              </p>
            ) : null}
            {error ? (
              <Alert tone="bad" role="alert">
                {error}
              </Alert>
            ) : null}
          </DialogBody>
          <DialogActions>
            <Button render={<DialogClose />}>{t('common.cancel')}</Button>
            <Button type="submit" variant="primary" disabled={reconcile.isPending}>
              {t('reconcile.submit')}
            </Button>
          </DialogActions>
        </form>
      </DialogPopup>
    </Dialog>
  )
}
