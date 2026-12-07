import { useState } from 'react'
import { Link, useParams } from 'react-router'
import { useMutation } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { useLocale } from 'dowel-ui'
import { ArrowLeft, Undo2 } from 'lucide-react'
import { Money } from '@/components/Money'
import { Button } from '@/components/ui/button'
import {
  ConfirmDialog,
  ConfirmDialogActions,
  ConfirmDialogClose,
  ConfirmDialogDescription,
  ConfirmDialogHeader,
  ConfirmDialogPopup,
  ConfirmDialogTitle,
  ConfirmDialogTrigger,
} from '@/components/ui/confirm-dialog'
import { Drawer } from '@/components/ui/drawer'
import { EmptyState } from '@/components/ui/empty-state'
import { Container, PageHeader } from '@/components/ui/page-header'
import { Panel } from '@/components/ui/panel'
import { QueryState } from '@/components/ui/query-state'
import { StatRow, StatTile } from '@/components/ui/stat-tile'
import { useToastManager } from '@/components/ui/toast'
import { api } from '@/lib/api'
import { formatDay, formatListDay } from '@/lib/dates'
import { sign } from '@/lib/decimal'
import { formatMoney } from '@/lib/money'
import { useAccounts, useBalances, useBooksChanged, useReconciliations } from '@/lib/ledger'
import { problem } from '@/lib/problem'
import type { Account, Balance, Reconciliation } from '@/lib/types'
import { BalanceLine } from '@/pages/accounts/BalanceLine'
import { Reconcile } from '@/pages/accounts/Reconcile'
import { ReconciledMark } from '@/pages/accounts/Reconciled'
import { EntryDetail } from '@/pages/entries/EntryDetail'

/**
 * One account: what it holds, whether that was checked against the bank, how
 * it went day by day, and every time it was reconciled - with the way to do it
 * again, which once a week should take a minute.
 */
export function AccountPage() {
  const { t } = useTranslation()
  const { id = '' } = useParams()
  const accounts = useAccounts()
  const balances = useBalances(undefined)
  const account = accounts.data?.find((each) => each.id === id)
  const balance = balances.data?.accounts.find((each) => each.account_id === id)

  return (
    <Container className="flex flex-col gap-4">
      <Link to="/accounts" className="inline-flex items-center gap-1 text-sm text-dim hover:text-accent">
        <ArrowLeft aria-hidden className="size-4" />
        {t('account.all')}
      </Link>
      <QueryState
        pending={accounts.isPending || balances.isPending}
        error={accounts.error ?? balances.error}
        empty={accounts.data !== undefined && account === undefined}
        emptyState={<EmptyState title={t('account.notFound')} body={t('account.notFoundBody')} />}
        errorLabels={{ title: t('common.loadFailed') }}
        onRetry={() => void (accounts.error ? accounts.refetch() : balances.refetch())}
        retryLabel={t('common.retry')}
      >
        {account ? <Screen account={account} balance={balance} /> : null}
      </QueryState>
    </Container>
  )
}

function Screen({ account, balance }: { account: Account; balance: Balance | undefined }) {
  const { t } = useTranslation()
  const reconciliations = useReconciliations(account.id)
  const [opened, setOpened] = useState<string | null>(null)
  const held = balance !== undefined && balance.available !== balance.amount

  // A column of its own: the QueryState around this screen wraps it in a box
  // the page's gap does not reach into.
  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        title={account.name}
        description={`${t(`accountKind.${account.kind}`)} · ${account.currency}`}
        actions={account.closed_at ? null : <Reconcile account={account} balance={balance} lastOn={reconciliations.data?.[0]?.on} />}
        className="mb-0"
      />
      <Panel className="flex flex-col gap-4 p-4">
        <StatRow>
          <StatTile
            size="lg"
            label={t('accounts.balance')}
            value={balance ? <Money amount={balance.amount} currency={account.currency} /> : '-'}
            delta={<ReconciledMark reconciled={balance?.reconciled} currency={account.currency} />}
          />
          {held && balance ? <StatTile label={t('accounts.available')} value={<Money amount={balance.available} currency={account.currency} />} /> : null}
        </StatRow>
        <BalanceLine account={account} />
        <Link to={`/entries?account=${account.id}`} className="self-start text-sm text-accent hover:underline">
          {t('accounts.showEntries')}
        </Link>
      </Panel>
      <section className="flex flex-col gap-2">
        <h2 className="caption">{t('account.reconciliations')}</h2>
        <QueryState
          pending={reconciliations.isPending}
          error={reconciliations.error}
          empty={reconciliations.data?.length === 0}
          emptyState={<p className="text-sm text-dim">{t('account.noReconciliations')}</p>}
          errorLabels={{ title: t('common.loadFailed') }}
          onRetry={() => void reconciliations.refetch()}
          retryLabel={t('common.retry')}
        >
          <Panel className="divide-y divide-line">
            {(reconciliations.data ?? []).map((reconciliation) => (
              <ReconciliationRow key={reconciliation.id} reconciliation={reconciliation} currency={account.currency} onOpen={setOpened} />
            ))}
          </Panel>
        </QueryState>
      </section>
      <Drawer swipeDirection="right" open={opened !== null} onOpenChange={(isOpen) => (isOpen ? undefined : setOpened(null))}>
        {opened ? <EntryDetail id={opened} onDone={() => setOpened(null)} /> : null}
      </Drawer>
    </div>
  )
}

interface ReconciliationRowProps {
  reconciliation: Reconciliation
  currency: string
  onOpen: (entryId: string) => void
}

/** One reconciliation: the day, what was read, what the books did about it,
 * whether they have moved since, and the way to take it back. */
function ReconciliationRow({ reconciliation, currency, onOpen }: ReconciliationRowProps) {
  const { t } = useTranslation()
  const locale = useLocale()
  const toasts = useToastManager()
  const changed = useBooksChanged()
  const day = formatListDay(reconciliation.on, locale)
  const posted = sign(reconciliation.difference) !== 0

  const takeBack = useMutation({
    mutationFn: () => api.deleteReconciliation(reconciliation.id),
    onSuccess: () => {
      void changed()
      toasts.add({ type: 'success', title: t('account.takenBack', { day }) })
    },
    onError: (error: Error) => toasts.add({ type: 'error', title: problem(error, t) }),
  })

  return (
    <div className="flex items-start justify-between gap-3 px-3 py-2.5">
      <div className="flex min-w-0 flex-col gap-0.5">
        <span className="font-medium text-text">{day}</span>
        <span className="text-sm text-dim">
          {t('account.read')} <Money amount={reconciliation.balance} currency={currency} />
          {' · '}
          {posted ? (
            reconciliation.entry_id ? (
              <Button variant="link" onClick={() => onOpen(reconciliation.entry_id!)}>
                {t('account.posted', { amount: formatMoney(reconciliation.difference, currency, locale, { signDisplay: 'exceptZero' }) })}
              </Button>
            ) : (
              <span>
                {t('account.postedGone', { amount: formatMoney(reconciliation.difference, currency, locale, { signDisplay: 'exceptZero' }) })}
              </span>
            )
          ) : (
            t('account.agreed')
          )}
        </span>
        {sign(reconciliation.off_by) !== 0 ? (
          <span className="text-sm text-warn">
            {t('account.movedBy', { amount: formatMoney(reconciliation.off_by, currency, locale, { signDisplay: 'exceptZero' }) })}
          </span>
        ) : null}
      </div>
      <ConfirmDialog>
        <ConfirmDialogTrigger
          render={<Button variant="icon" size="icon-sm" aria-label={t('account.takeBackLabel', { day })} disabled={takeBack.isPending} />}
        >
          <Undo2 aria-hidden />
        </ConfirmDialogTrigger>
        <ConfirmDialogPopup>
          <ConfirmDialogHeader>
            <ConfirmDialogTitle>{t('account.takeBackTitle', { day: formatDay(reconciliation.on, locale) })}</ConfirmDialogTitle>
            <ConfirmDialogDescription>{posted ? t('account.takeBackPosted') : t('account.takeBackAgreed')}</ConfirmDialogDescription>
          </ConfirmDialogHeader>
          <ConfirmDialogActions>
            <Button render={<ConfirmDialogClose />}>{t('common.cancel')}</Button>
            <Button variant="danger" render={<ConfirmDialogClose />} onClick={() => takeBack.mutate()}>
              {t('account.takeBack')}
            </Button>
          </ConfirmDialogActions>
        </ConfirmDialogPopup>
      </ConfirmDialog>
    </div>
  )
}
