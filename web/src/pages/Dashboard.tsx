import { useEffect, useRef } from 'react'
import { Link } from 'react-router'
import { useTranslation } from 'react-i18next'
import { Money } from '@/components/Money'
import { EmptyState } from '@/components/ui/empty-state'
import { Container, PageHeader } from '@/components/ui/page-header'
import { QueryState } from '@/components/ui/query-state'
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from '@/components/ui/select'
import { useToastManager } from '@/components/ui/toast'
import { api } from '@/lib/api'
import { useChooseCurrency, useOverview } from '@/lib/dashboard'
import { useAccounts } from '@/lib/ledger'
import { problem } from '@/lib/problem'
import type { AccountGroup, Overview } from '@/lib/types'
import { Cashflow } from '@/pages/dashboard/Cashflow'
import { PaydayPanel } from '@/pages/dashboard/Payday'
import { SincePanel } from '@/pages/dashboard/Since'
import { Spending } from '@/pages/dashboard/Spending'
import { WorthPanel } from '@/pages/dashboard/Worth'
import { NewAccount } from '@/pages/accounts/NewAccount'

/**
 * The first screen: what a person is worth, how it got here, what changed
 * since they last looked, what is free until payday, where the money goes,
 * and their accounts the way they keep them - all in one currency.
 */
export function Dashboard() {
  const { t } = useTranslation()
  const overview = useOverview()
  const accounts = useAccounts()
  useVisit()

  const empty = accounts.data !== undefined && accounts.data.length === 0
  return (
    <Container>
      <PageHeader
        title={t('overview.title')}
        description={t('overview.description')}
        actions={overview.data ? <CurrencyChoice overview={overview.data} /> : null}
      />
      <QueryState
        pending={overview.isPending || accounts.isPending}
        error={overview.error ?? accounts.error}
        empty={empty}
        emptyState={<EmptyState title={t('accounts.emptyTitle')} body={t('accounts.emptyBody')} action={<NewAccount />} />}
        errorLabels={{ title: t('common.loadFailed') }}
        onRetry={() => void overview.refetch()}
        retryLabel={t('common.retry')}
      >
        {overview.data ? <Screen overview={overview.data} /> : null}
      </QueryState>
    </Container>
  )
}

function Screen({ overview }: { overview: Overview }) {
  const currency = overview.worth.currency
  return (
    <div className="flex flex-col gap-4">
      <WorthPanel worth={overview.worth} />
      {/* Side by side when there is something since the last visit; the
          payday panel alone takes the width. */}
      {overview.since ? (
        <div className="grid gap-4 md:grid-cols-2">
          <SincePanel since={overview.since} worth={overview.worth} />
          <PaydayPanel payday={overview.payday} currency={currency} />
        </div>
      ) : (
        <PaydayPanel payday={overview.payday} currency={currency} />
      )}
      <Cashflow currency={currency} />
      <Spending currency={currency} />
      <Groups groups={overview.groups} currency={currency} />
    </div>
  )
}

/** Today's visit, said once per screen: "since you were last here" is since
 * the last day before today this was said. */
function useVisit() {
  const said = useRef(false)
  useEffect(() => {
    if (said.current) return
    said.current = true
    // A visit that does not reach the server costs only tomorrow's "since":
    // nothing on this screen waits for it or reports it.
    api.visit().catch(() => undefined)
  }, [])
}

/** The currency every total is added up in: the person's own, chosen here
 * once for every screen and the history alike. */
function CurrencyChoice({ overview }: { overview: Overview }) {
  const { t } = useTranslation()
  const toasts = useToastManager()
  const choose = useChooseCurrency()
  const accounts = useAccounts()
  const held = new Set((accounts.data ?? []).filter((account) => !account.closed_at).map((account) => account.currency))
  held.add(overview.worth.currency)
  const currencies = [...held].sort()
  if (currencies.length < 2) return null
  const items = Object.fromEntries(currencies.map((code) => [code, code]))
  return (
    <Select
      items={items}
      value={overview.worth.currency}
      onValueChange={(value) =>
        choose.mutate(value as string, { onError: (error: Error) => toasts.add({ type: 'error', title: problem(error, t) }) })
      }
    >
      <SelectTrigger aria-label={t('overview.currency')} className="w-28" size="sm">
        <SelectValue />
      </SelectTrigger>
      <SelectPopup>
        {currencies.map((code) => (
          <SelectItem key={code} value={code}>
            {code}
          </SelectItem>
        ))}
      </SelectPopup>
    </Select>
  )
}

/** The accounts by kind, the way the person keeps them; arranged on the
 * accounts screen. */
function Groups({ groups, currency }: { groups: AccountGroup[]; currency: string }) {
  const { t } = useTranslation()
  if (groups.length === 0) return null
  return (
    <section aria-labelledby="overview-accounts" className="flex flex-col gap-2">
      <div className="flex items-baseline justify-between gap-3">
        <h2 id="overview-accounts" className="caption">
          {t('overview.accounts')}
        </h2>
        <Link to="/accounts" className="text-sm text-dim hover:text-accent">
          {t('overview.arrange')}
        </Link>
      </div>
      <div className="grid items-start gap-4 md:grid-cols-2">
        {groups.map((group) => (
          <div key={group.kind} className="rounded-lg border border-line bg-raise">
            <div className="flex items-baseline justify-between gap-3 border-b border-line px-3 py-2">
              <h3 className="text-sm font-semibold text-text">{t(`accountKind.${group.kind}`)}</h3>
              <Money amount={group.value} currency={currency} className="text-sm font-semibold text-text" />
            </div>
            <ul className="divide-y divide-line">
              {group.accounts.map((account) => (
                <li key={account.account_id} className="flex items-baseline justify-between gap-3 px-3 py-2 text-sm">
                  <Link to={`/entries?account=${account.account_id}`} className="min-w-0 truncate text-text hover:text-accent">
                    {account.name}
                  </Link>
                  <span className="flex flex-col items-end">
                    {/* The money as its bank says it; under it, what the
                        account adds to the total, when that is another figure. */}
                    <Money amount={account.balance} currency={account.currency} />
                    {account.positions ? (
                      <span className="text-xs text-dim">
                        {t('overview.withPositions')} <Money amount={account.positions} currency={currency} />
                      </span>
                    ) : null}
                    {account.left_out?.includes(account.currency) ? (
                      <span className="text-xs text-warn">{t('accounts.noRate')}</span>
                    ) : account.positions ? (
                      <span className="text-xs text-dim">
                        {t('overview.inAll')} <Money amount={account.value} currency={currency} />
                      </span>
                    ) : account.currency !== currency ? (
                      <Money amount={account.value} currency={currency} className="text-xs text-dim" />
                    ) : null}
                  </span>
                </li>
              ))}
            </ul>
          </div>
        ))}
      </div>
    </section>
  )
}
