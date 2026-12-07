import { render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { Route, Routes } from 'react-router'
import { describe, expect, it } from 'vitest'
import { addDays } from '@/components/ui/calendar-math'
import { today } from '@/lib/dates'
import { AccountPage } from '@/pages/Account'
import { app, json, signedIn } from '@/test/server'

const plain = (text: string | null) => (text ?? '').replace(/\s/g, ' ')

const NOW = today()
/** The last reconciliation: a week ago. */
const LAST = addDays(NOW, -7)

const ACCOUNTS = [{ id: 'a1', kind: 'cash', name: 'Wallet', currency: 'PYG', opening_balance: '0', closed_at: null }]

const balances = (offBy: string) => ({
  as_of: NOW,
  accounts: [
    {
      account_id: 'a1',
      name: 'Wallet',
      currency: 'PYG',
      amount: '1250000.000000000000000000',
      available: '1250000.000000000000000000',
      reconciled: { on: LAST, balance: '1250000', off_by: offBy },
    },
  ],
})

const RECONCILIATIONS = [
  { id: 'r1', account_id: 'a1', on: LAST, balance: '1250000', difference: '-30000', entry_id: 'e9', off_by: '0', created_at: `${LAST}T20:00:00Z` },
]

/** The account's balance on each day asked for: a million and a quarter. */
const DAYS = (_: unknown, url: URL) => {
  const from = url.searchParams.get('from')!
  const to = url.searchParams.get('to')!
  const days = []
  for (let on = from; on <= to; on = addDays(on, 1)) days.push({ on, balance: '1250000' })
  return Response.json({ account_id: 'a1', currency: 'PYG', since: '2026-01-01', days })
}

const books = (offBy = '0') => ({
  '/api/v1/ledger/accounts': json(ACCOUNTS),
  '/api/v1/ledger/balances': json(balances(offBy)),
  '/api/v1/ledger/accounts/a1/reconciliations': json(RECONCILIATIONS),
  '/api/v1/ledger/accounts/a1/balances': DAYS,
  '/api/v1/ledger/gaps': (_: unknown, url: URL) =>
    Response.json({ from: url.searchParams.get('from'), to: url.searchParams.get('to'), days: [addDays(NOW, -2)] }),
})

const page = () =>
  app(
    <Routes>
      <Route path="/accounts/:id" element={<AccountPage />} />
    </Routes>,
    '/accounts/a1',
  )

describe('An account', () => {
  it('shows what it holds, that it was reconciled, and the line of how it went', async () => {
    signedIn(books())
    render(page())
    expect(await screen.findByRole('heading', { name: 'Wallet' })).toBeTruthy()
    expect(await screen.findByText(/^Reconciled /)).toBeTruthy()
    expect(await screen.findByRole('img', { name: /^The balance of Wallet at the end of each day/ })).toBeTruthy()
    // Every reconciliation, with what it posted.
    expect(plain((await screen.findByText(/posted$/)).textContent)).toBe('-₲30,000 posted')
  })

  it('says what the books say and how far apart they are before posting the difference', async () => {
    const requests = signedIn({
      ...books(),
      'POST /api/v1/ledger/accounts/a1/reconciliations': json(
        { id: 'r2', account_id: 'a1', on: NOW, balance: '1245000', difference: '-5000', entry_id: 'e10', off_by: '0', created_at: `${NOW}T20:00:00Z` },
        201,
      ),
    })
    render(page())
    await userEvent.click(await screen.findByRole('button', { name: 'Reconcile' }))
    const dialog = await screen.findByRole('dialog', { name: 'Reconcile Wallet' })
    expect(plain((await within(dialog).findByText(/^The books say/)).textContent)).toContain('₲1,250,000')
    // The gaps are looked for since the last reconciliation, up to yesterday.
    expect(requests.some((sent) => sent.path === `/api/v1/ledger/gaps?from=${addDays(LAST, 1)}&to=${addDays(NOW, -1)}`)).toBe(true)
    expect(within(dialog).getByText(/^Nothing was recorded on/)).toBeTruthy()

    await userEvent.type(within(dialog).getByRole('textbox', { name: /Balance at the bank/ }), '1245000')
    expect(plain(within(dialog).getByText(/^The difference will be posted/).textContent)).toContain('-₲5,000')
    await userEvent.click(within(dialog).getByRole('button', { name: 'Reconcile' }))
    await screen.findByText('Wallet is reconciled: -₲5,000 posted as unaccounted.')
    expect(requests.find((sent) => sent.method === 'POST')?.body).toEqual({ balance: '1245000', on: NOW })
  })

  it('says when the books moved since, and takes a reconciliation back with its difference', async () => {
    const requests = signedIn({
      ...books('-7000'),
      'DELETE /api/v1/ledger/reconciliations/r1': () => new Response(null, { status: 204 }),
    })
    render(page())
    expect(plain((await screen.findByText(/the books moved by/)).textContent)).toContain('-₲7,000')
    await userEvent.click(await screen.findByRole('button', { name: /^Take back the reconciliation of/ }))
    const confirm = await screen.findByRole('alertdialog')
    expect(within(confirm).getByText(/goes to the trash with it/)).toBeTruthy()
    await userEvent.click(within(confirm).getByRole('button', { name: 'Take back' }))
    await waitFor(() => expect(requests.some((sent) => sent.method === 'DELETE' && sent.path === '/api/v1/ledger/reconciliations/r1')).toBe(true))
  })

  it('says when there is no such account', async () => {
    signedIn({ ...books(), '/api/v1/ledger/accounts': json([]) })
    render(page())
    expect(await screen.findByText('No such account')).toBeTruthy()
  })
})
