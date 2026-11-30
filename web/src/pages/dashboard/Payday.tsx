import { useState, type FormEvent } from 'react'
import { useMutation } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { useLocale } from 'dowel-ui'
import { AlertTriangle, Trash2 } from 'lucide-react'
import { AmountInput } from '@/components/AmountInput'
import { Money } from '@/components/Money'
import { Alert } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { DatePicker } from '@/components/ui/date-picker'
import { Dialog, DialogActions, DialogBody, DialogClose, DialogHeader, DialogPopup, DialogTitle } from '@/components/ui/dialog'
import { Field } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { Panel } from '@/components/ui/panel'
import { StatRow, StatTile } from '@/components/ui/stat-tile'
import { useToastManager } from '@/components/ui/toast'
import { api } from '@/lib/api'
import { formatDay, today } from '@/lib/dates'
import { parseAmount, sign } from '@/lib/decimal'
import { useBooksChanged } from '@/lib/ledger'
import { problem } from '@/lib/problem'
import type { Bill, IsoDate, Payday } from '@/lib/types'

/**
 * What is free to spend each day until the next pay: what the everyday
 * accounts have, less the bills due by then, over the days left. Said by hand
 * until regular income knows the day.
 */
export function PaydayPanel({ payday, currency }: { payday: Payday | undefined; currency: string }) {
  const { t } = useTranslation()
  const locale = useLocale()

  if (!payday) {
    return (
      <Panel className="flex flex-col items-start gap-3 p-4">
        <h2 className="caption">{t('payday.title')}</h2>
        <p className="text-sm text-dim">{t('payday.ask')}</p>
        <SetPayday currency={currency} />
      </Panel>
    )
  }

  const come = payday.days <= 0
  const short = payday.per_day !== undefined && sign(payday.per_day) < 0
  return (
    <Panel className="flex flex-col gap-3 p-4">
      <div className="flex flex-wrap items-baseline justify-between gap-2">
        <h2 className="caption">{t('payday.until', { date: formatDay(payday.on, locale) })}</h2>
        <span className="text-sm text-dim">{come ? t('payday.come') : t('payday.daysLeft', { count: payday.days })}</span>
      </div>
      {come ? (
        <p className="text-sm text-dim">{t('payday.next')}</p>
      ) : (
        <StatRow>
          <StatTile
            label={t('payday.perDay')}
            value={payday.per_day !== undefined ? <Money amount={payday.per_day} currency={currency} /> : '—'}
            {...(short ? { tone: 'bad' as const, icon: <AlertTriangle className="size-4" /> } : { tone: 'accent' as const })}
          />
          <StatTile label={t('payday.available')} value={<Money amount={payday.available} currency={currency} />} />
          <StatTile label={t('payday.bills')} value={<Money amount={payday.bills_total} currency={currency} />} />
        </StatRow>
      )}
      {short ? <p className="text-sm text-bad">{t('payday.short')}</p> : null}
      {payday.amount && payday.amount_currency ? (
        <p className="text-sm text-dim">
          {t('payday.expected')} <Money amount={payday.amount} currency={payday.amount_currency} />
        </p>
      ) : null}
      {payday.left_out?.length ? <p className="text-sm text-warn">{t('accounts.unconverted', { currencies: payday.left_out.join(', ') })}</p> : null}
      {payday.bills.length > 0 ? <Bills bills={payday.bills} payday={payday.on} /> : null}
      <div className="flex flex-wrap gap-2">
        <AddBill currency={currency} />
        <SetPayday currency={currency} payday={payday} />
        <ForgetPayday />
      </div>
    </Panel>
  )
}

/** The bills, by the day each is due; one outside today to payday is listed
 * but not counted. */
function Bills({ bills, payday }: { bills: Bill[]; payday: IsoDate }) {
  const { t } = useTranslation()
  const locale = useLocale()
  const toasts = useToastManager()
  const changed = useBooksChanged()
  const remove = useMutation({
    mutationFn: (id: string) => api.removeBill(id),
    onSettled: () => void changed(),
    onError: (error: Error) => toasts.add({ type: 'error', title: problem(error, t) }),
  })
  const now = today()
  return (
    <ul className="divide-y divide-line rounded-md border border-line">
      {bills.map((bill) => {
        const counted = bill.due_on >= now && bill.due_on <= payday
        return (
          <li key={bill.id} className="flex items-center gap-2 px-3 py-1.5 text-sm">
            <span className="w-20 shrink-0 text-dim tabular-nums">{formatDay(bill.due_on, locale, { year: undefined })}</span>
            <span className={`min-w-0 flex-1 truncate ${counted ? 'text-text' : 'text-faint line-through'}`}>{bill.name}</span>
            <Money amount={bill.amount} currency={bill.currency} className={counted ? 'text-text' : 'text-faint'} />
            {counted ? null : <span className="sr-only">{t('payday.notCounted')}</span>}
            <Button
              variant="icon"
              size="icon-sm"
              aria-label={t('payday.removeBill', { name: bill.name })}
              disabled={remove.isPending}
              onClick={() => remove.mutate(bill.id)}
            >
              <Trash2 aria-hidden />
            </Button>
          </li>
        )
      })}
    </ul>
  )
}

/** Saying the day of the next pay, and what is expected then. */
function SetPayday({ currency, payday }: { currency: string; payday?: Payday }) {
  const { t } = useTranslation()
  const locale = useLocale()
  const changed = useBooksChanged()
  const [open, setOpen] = useState(false)
  const [on, setOn] = useState<IsoDate | undefined>(payday?.on)
  const [amount, setAmount] = useState(payday?.amount ?? '')
  const [problemText, setProblem] = useState<string | null>(null)
  const expectedCurrency = payday?.amount_currency ?? currency

  const save = useMutation({
    mutationFn: api.setPayday,
    onSuccess: () => {
      void changed()
      setOpen(false)
    },
    onError: (error: Error) => setProblem(problem(error, t)),
  })

  function submit(event: FormEvent) {
    event.preventDefault()
    setProblem(null)
    if (!on) {
      setProblem(t('payday.dayRequired'))
      return
    }
    const parsed = amount.trim() === '' ? undefined : parseAmount(amount, locale, expectedCurrency)
    if (parsed === null) {
      setProblem(t('form.notAnAmount'))
      return
    }
    save.mutate(parsed === undefined ? { on } : { on, amount: parsed, currency: expectedCurrency })
  }

  return (
    <Dialog open={open} onOpenChange={setOpen}>
      <Button size="sm" variant={payday ? 'ghost' : 'primary'} onClick={() => setOpen(true)}>
        {payday ? t('payday.change') : t('payday.set')}
      </Button>
      <DialogPopup>
        <form onSubmit={submit} className="contents">
          <DialogHeader>
            <DialogTitle>{t('payday.setTitle')}</DialogTitle>
          </DialogHeader>
          <DialogBody className="flex flex-col gap-4">
            <Field label={t('payday.day')} required>
              <DatePicker
                value={on}
                onValueChange={setOn}
                min={today()}
                placeholder={t('payday.day')}
                previousMonthLabel={t('calendar.previous')}
                nextMonthLabel={t('calendar.next')}
              />
            </Field>
            <Field label={t('payday.amount', { currency: expectedCurrency })} help={t('payday.amountHelp')}>
              <AmountInput value={amount} onChange={(event) => setAmount(event.target.value)} placeholder="0" />
            </Field>
            {problemText ? (
              <Alert tone="bad" role="alert">
                {problemText}
              </Alert>
            ) : null}
          </DialogBody>
          <DialogActions>
            <Button render={<DialogClose />}>{t('common.cancel')}</Button>
            <Button type="submit" variant="primary" disabled={save.isPending}>
              {t('common.save')}
            </Button>
          </DialogActions>
        </form>
      </DialogPopup>
    </Dialog>
  )
}

/** A bill to pay before payday. */
function AddBill({ currency }: { currency: string }) {
  const { t } = useTranslation()
  const locale = useLocale()
  const changed = useBooksChanged()
  const [open, setOpen] = useState(false)
  const [name, setName] = useState('')
  const [amount, setAmount] = useState('')
  const [code, setCode] = useState(currency)
  const [due, setDue] = useState<IsoDate | undefined>(today())
  const [problemText, setProblem] = useState<string | null>(null)

  const add = useMutation({
    mutationFn: api.addBill,
    onSuccess: () => {
      void changed()
      setOpen(false)
      setName('')
      setAmount('')
    },
    onError: (error: Error) => setProblem(problem(error, t)),
  })

  function submit(event: FormEvent) {
    event.preventDefault()
    setProblem(null)
    const parsed = parseAmount(amount, locale, code)
    if (parsed === null || !due) {
      setProblem(parsed === null ? t('form.notAnAmount') : t('payday.dayRequired'))
      return
    }
    add.mutate({ name: name.trim(), amount: parsed, currency: code.trim().toUpperCase(), due_on: due })
  }

  return (
    <Dialog open={open} onOpenChange={setOpen}>
      <Button size="sm" variant="ghost" onClick={() => setOpen(true)}>
        {t('payday.addBill')}
      </Button>
      <DialogPopup>
        <form onSubmit={submit} className="contents">
          <DialogHeader>
            <DialogTitle>{t('payday.addBillTitle')}</DialogTitle>
          </DialogHeader>
          <DialogBody className="flex flex-col gap-4">
            <Field label={t('payday.billName')} required>
              <Input required value={name} onChange={(event) => setName(event.target.value)} autoFocus />
            </Field>
            <div className="grid grid-cols-[1fr_6rem] gap-3">
              <Field label={t('payday.billAmount')} required>
                <AmountInput required value={amount} onChange={(event) => setAmount(event.target.value)} placeholder="0" />
              </Field>
              <Field label={t('accounts.currency')} required>
                <Input
                  required
                  value={code}
                  onChange={(event) => setCode(event.target.value.toUpperCase())}
                  maxLength={5}
                  autoCapitalize="characters"
                  autoComplete="off"
                  className="font-mono uppercase"
                />
              </Field>
            </div>
            <Field label={t('payday.due')} required>
              <DatePicker
                value={due}
                onValueChange={setDue}
                placeholder={t('payday.due')}
                previousMonthLabel={t('calendar.previous')}
                nextMonthLabel={t('calendar.next')}
              />
            </Field>
            {problemText ? (
              <Alert tone="bad" role="alert">
                {problemText}
              </Alert>
            ) : null}
          </DialogBody>
          <DialogActions>
            <Button render={<DialogClose />}>{t('common.cancel')}</Button>
            <Button type="submit" variant="primary" disabled={add.isPending}>
              {t('payday.addBill')}
            </Button>
          </DialogActions>
        </form>
      </DialogPopup>
    </Dialog>
  )
}

/** Forgetting the payday and its bills. */
function ForgetPayday() {
  const { t } = useTranslation()
  const toasts = useToastManager()
  const changed = useBooksChanged()
  const forget = useMutation({
    mutationFn: api.forgetPayday,
    onSettled: () => void changed(),
    onError: (error: Error) => toasts.add({ type: 'error', title: problem(error, t) }),
  })
  return (
    <Button size="sm" variant="danger" disabled={forget.isPending} onClick={() => forget.mutate()}>
      {t('payday.forget')}
    </Button>
  )
}
