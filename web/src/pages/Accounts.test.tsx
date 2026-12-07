import { render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'
import { Accounts } from '@/pages/Accounts'
import { app, json, signedIn } from '@/test/server'

const plain = (text: string | null) => (text ?? '').replace(/\s/g, ' ')

const ACCOUNTS = [
  { id: 'a1', kind: 'cash', name: 'Wallet', currency: 'PYG', opening_balance: '0', closed_at: null },
  { id: 'a2', kind: 'bank', name: 'Itaú', currency: 'PYG', opening_balance: '0', closed_at: null },
  { id: 'a3', kind: 'crypto_wallet', name: 'Cold', currency: 'BTC', opening_balance: '0', closed_at: null },
  { id: 'a4', kind: 'card', name: 'Old card', currency: 'USD', opening_balance: '0', closed_at: '2026-01-01T00:00:00Z' },
]

const BALANCES = {
  as_of: '2026-10-08',
  accounts: [
    // As the server writes them: eighteen decimals, whatever the currency.
    { account_id: 'a1', name: 'Wallet', currency: 'PYG', amount: '1250000.000000000000000000', available: '1250000.000000000000000000' },
    { account_id: 'a2', name: 'Itaú', currency: 'PYG', amount: '8000000.000000000000000000', available: '7820000.000000000000000000' },
    { account_id: 'a3', name: 'Cold', currency: 'BTC', amount: '0.015000000000000000', available: '0.015000000000000000' },
  ],
  total: { currency: 'PYG', amount: '9250000', available: '9070000', unconverted: ['BTC'] },
}

/** The person's currency, as the dashboard keeps it. */
const READING = { '/api/v1/dashboard/currency': json({ currency: 'PYG', chosen: false }) }

describe('Accounts', () => {
  it('writes guaraníes without kopecks, and a coin with its digits', async () => {
    signedIn({ '/api/v1/ledger/accounts': json(ACCOUNTS), '/api/v1/ledger/balances': json(BALANCES), ...READING })
    render(app(<Accounts />))
    const wallet = (await screen.findByRole('link', { name: 'Wallet' })).closest('tr')!
    expect(plain(within(wallet).getAllByText(/₲/)[0]!.textContent)).toBe('₲1,250,000')
    const cold = screen.getByRole('link', { name: 'Cold' }).closest('tr')!
    expect(plain(cold.textContent)).toContain('0.015 BTC')
  })

  it('marks an account reconciled while its books still agree, and says when they moved since', async () => {
    const reconciled = {
      ...BALANCES,
      accounts: BALANCES.accounts.map((each) =>
        each.account_id === 'a1'
          ? { ...each, reconciled: { on: '2026-10-05', balance: '1250000', off_by: '0' } }
          : each.account_id === 'a2'
            ? { ...each, reconciled: { on: '2026-10-04', balance: '8000000', off_by: '-15000' } }
            : each,
      ),
    }
    signedIn({ '/api/v1/ledger/accounts': json(ACCOUNTS), '/api/v1/ledger/balances': json(reconciled), ...READING })
    render(app(<Accounts />))
    const wallet = (await screen.findByRole('link', { name: 'Wallet' })).closest('tr')!
    expect(plain(wallet.textContent)).toContain('Reconciled Oct 5')
    expect(screen.getByRole('link', { name: 'Wallet' }).getAttribute('href')).toBe('/accounts/a1')
    const bank = screen.getByRole('link', { name: 'Itaú' }).closest('tr')!
    expect(plain(bank.textContent)).toContain('Reconciled Oct 4; the books moved by -₲15,000 since')
    // An account never reconciled says nothing of it in the list.
    expect(plain(screen.getByRole('link', { name: 'Cold' }).closest('tr')!.textContent)).not.toContain('reconciled')
  })

  it('names the currencies the total leaves out', async () => {
    signedIn({ '/api/v1/ledger/accounts': json(ACCOUNTS), '/api/v1/ledger/balances': json(BALANCES), ...READING })
    render(app(<Accounts />))
    expect(await screen.findByText('Not counted - no rate known for BTC.')).toBeTruthy()
    expect(plain(screen.getByText('₲9,250,000').textContent)).toBe('₲9,250,000')
  })

  it('shows what is available only where something is held', async () => {
    signedIn({ '/api/v1/ledger/accounts': json(ACCOUNTS), '/api/v1/ledger/balances': json(BALANCES), ...READING })
    render(app(<Accounts />))
    expect(await screen.findByRole('columnheader', { name: 'Available' })).toBeTruthy()
    const bank = screen.getByRole('link', { name: 'Itaú' }).closest('tr')!
    expect(plain(bank.textContent)).toContain('₲7,820,000')
  })

  it('keeps a closed account apart, with a way back', async () => {
    signedIn({ '/api/v1/ledger/accounts': json(ACCOUNTS), '/api/v1/ledger/balances': json(BALANCES), ...READING })
    render(app(<Accounts />))
    const closed = await screen.findByRole('heading', { name: 'Closed accounts' })
    const section = closed.closest('section')!
    expect(within(section).getByText('Old card')).toBeTruthy()
    expect(within(section).getByRole('button', { name: 'Reopen' })).toBeTruthy()
    expect(screen.queryByRole('link', { name: 'Old card' })?.closest('tr')).toBeFalsy()
  })

  it('heads each kind of account, and moves an account and a whole group in the order', async () => {
    const order = () => new Response(null, { status: 204 })
    const requests = signedIn({
      '/api/v1/ledger/accounts': json(ACCOUNTS),
      '/api/v1/ledger/balances': json(BALANCES),
      'PUT /api/v1/ledger/accounts/order': order,
      ...READING,
    })
    render(app(<Accounts />))
    await screen.findByRole('link', { name: 'Wallet' })
    const headings = screen.getAllByRole('row').map((row) => row.querySelector('.caption')?.textContent).filter(Boolean)
    expect(headings).toEqual(['Cash', 'Bank account', 'Crypto wallet'])

    // A group moved up carries all of its accounts; the closed one stays last.
    await userEvent.click(screen.getByRole('button', { name: 'Arrange Crypto wallet' }))
    await userEvent.click(await screen.findByRole('menuitem', { name: 'Move the group up' }))
    await waitFor(() => expect(requests.find((sent) => sent.method === 'PUT')?.body).toEqual({ ids: ['a1', 'a3', 'a2', 'a4'] }))
  })

  it('adds the total up in the currency the person reads their money in, and changes it for every screen', async () => {
    const requests = signedIn({
      '/api/v1/ledger/accounts': json([...ACCOUNTS, { id: 'a5', kind: 'bank', name: 'Dollars', currency: 'USD', opening_balance: '0', closed_at: null }]),
      '/api/v1/ledger/balances': json(BALANCES),
      'PUT /api/v1/dashboard/currency': json({ currency: 'USD', chosen: true }),
      ...READING,
    })
    render(app(<Accounts />))
    await screen.findByText('Not counted - no rate known for BTC.')
    expect(requests.some((sent) => sent.path === '/api/v1/ledger/balances?currency=PYG')).toBe(true)
    await userEvent.click(screen.getByRole('combobox', { name: 'Total in' }))
    await userEvent.click(await screen.findByRole('option', { name: 'USD' }))
    await waitFor(() => expect(requests.find((sent) => sent.method === 'PUT')?.body).toEqual({ currency: 'USD' }))
  })

  it('invites the first account into empty books', async () => {
    signedIn({ '/api/v1/ledger/accounts': json([]), '/api/v1/ledger/balances': json({ as_of: '2026-10-08', accounts: [] }), ...READING })
    render(app(<Accounts />))
    expect(await screen.findByText('No accounts yet')).toBeTruthy()
  })
})
