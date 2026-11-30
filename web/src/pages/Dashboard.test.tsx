import { render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'
import { Dashboard } from '@/pages/Dashboard'
import { app, json, signedIn } from '@/test/server'

const plain = (text: string | null) => (text ?? '').replace(/\s/g, ' ')

const ACCOUNTS = [
  { id: 'a1', kind: 'cash', name: 'Wallet', currency: 'PYG', opening_balance: '0', closed_at: null },
  { id: 'a2', kind: 'bank', name: 'Itaú', currency: 'USD', opening_balance: '0', closed_at: null },
  { id: 'a3', kind: 'loan', name: 'Mortgage', currency: 'USD', opening_balance: '0', closed_at: null },
]

const OVERVIEW = {
  chosen: true,
  worth: { on: '2026-11-30', currency: 'USD', assets: '1100', liabilities: '3000', net: '-1900', left_out: ['XYZ', 'portfolio'] },
  groups: [
    { kind: 'cash', value: '100', accounts: [{ account_id: 'a1', name: 'Wallet', currency: 'PYG', balance: '590000', converted: '100', value: '100' }] },
    { kind: 'bank', value: '1000', accounts: [{ account_id: 'a2', name: 'Itaú', currency: 'USD', balance: '1000', converted: '1000', value: '1000' }] },
    { kind: 'loan', value: '-3000', accounts: [{ account_id: 'a3', name: 'Mortgage', currency: 'USD', balance: '-3000', converted: '-3000', value: '-3000' }] },
  ],
  since: { visit: '2026-11-27', worth: { on: '2026-11-27', currency: 'USD', assets: '1150', liabilities: '3000', net: '-1850' } },
  payday: {
    on: '2026-12-05',
    days: 5,
    amount: '1500',
    amount_currency: 'USD',
    available: '1100',
    bills_total: '110',
    per_day: '198',
    currency: 'USD',
    bills: [{ id: 'b1', name: 'Rent', amount: '100', currency: 'USD', due_on: '2026-12-01' }],
  },
}

const HISTORY = {
  currency: 'USD',
  days: [
    { on: '2026-10-31', currency: 'USD', assets: '1200', liabilities: '3000', net: '-1800' },
    { on: '2026-11-29', currency: 'USD', assets: '1110', liabilities: '3000', net: '-1890', left_out: ['USDT'] },
  ],
}

const CASHFLOW = {
  from: '2026-09-01',
  to: '2026-11-30',
  currency: 'USD',
  months: [
    { month: '2026-09', amounts: [] },
    { month: '2026-10', amounts: [{ currency: 'USD', spent: '700', earned: '1500' }], converted: { currency: 'USD', spent: '700', earned: '1500' } },
    { month: '2026-11', amounts: [{ currency: 'USD', spent: '1800', earned: '1500' }], converted: { currency: 'USD', spent: '1800', earned: '1500' } },
  ],
}

const CATEGORIES = [
  { id: 'food', parent_id: null, flow: 'expense', name: 'Food' },
  { id: 'groceries', parent_id: 'food', flow: 'expense', name: 'Groceries' },
  { id: 'rent', parent_id: null, flow: 'expense', name: 'Rent' },
]

const TOTALS = {
  by: 'category',
  currency: 'USD',
  groups: [
    { id: 'groceries', name: 'Groceries', amounts: [], converted: { currency: 'USD', spent: '60', earned: '0' } },
    { id: 'food', name: 'Food', amounts: [], converted: { currency: 'USD', spent: '40', earned: '0' } },
    { id: 'rent', name: 'Rent', amounts: [], converted: { currency: 'USD', spent: '400', earned: '0' } },
    { id: null, name: null, amounts: [], converted: { currency: 'USD', spent: '0', earned: '25' } },
  ],
}

const SCREEN = {
  '/api/v1/ledger/accounts': json(ACCOUNTS),
  '/api/v1/dashboard': json(OVERVIEW),
  '/api/v1/dashboard/worth': json(HISTORY),
  'POST /api/v1/dashboard/visits': json({ previous: '2026-11-27' }),
  '/api/v1/ledger/cashflow': json(CASHFLOW),
  '/api/v1/ledger/totals': json(TOTALS),
  '/api/v1/ledger/categories': json(CATEGORIES),
}

describe('Dashboard', () => {
  it('says what the person is worth, owing more than they have, and what it leaves out', async () => {
    const requests = signedIn(SCREEN)
    render(app(<Dashboard />, '/'))
    const net = await screen.findByText('Net worth')
    const tile = net.closest('dl')!
    expect(plain(tile.textContent)).toContain('-$1,900.00')
    // Owing is said with a mark, not by colour alone.
    expect(tile.querySelector('svg')).toBeTruthy()
    // The month's change against the day thirty days back.
    expect(plain(tile.textContent)).toContain('-$100.00 in 30 days')
    expect(screen.getByText('Not counted - no rate or price for XYZ, the portfolio (not answering).')).toBeTruthy()
    // A day of the line that left money out says so, so its dip is not read
    // as a loss.
    expect(await screen.findByText(/1 day here leaves out USDT/)).toBeTruthy()
    // Today's visit is said once.
    await waitFor(() => expect(requests.filter((sent) => sent.method === 'POST' && sent.path === '/api/v1/dashboard/visits')).toHaveLength(1))
  })

  it('says what changed since the last visit, from the day after it', async () => {
    const requests = signedIn(SCREEN)
    render(app(<Dashboard />, '/'))
    const heading = await screen.findByRole('heading', { name: 'Since Nov 27, 2026' })
    const panel = heading.parentElement!
    expect(plain(within(panel).getByText('Net worth moved').closest('dl')!.textContent)).toContain('-$50.00')
    await waitFor(() => expect(plain(within(panel).getByText('Went out').closest('dl')!.textContent)).toContain('$500.00'))
    expect(plain(within(panel).getByText('Came in').closest('dl')!.textContent)).toContain('$25.00')
    expect(requests.some((sent) => sent.path.startsWith('/api/v1/ledger/totals?by=category&from=2026-11-28&to=2026-11-30&currency=USD'))).toBe(true)
  })

  it('works out free money until payday, and sets the next one', async () => {
    const requests = signedIn({ ...SCREEN, 'PUT /api/v1/dashboard/payday': () => new Response(null, { status: 204 }) })
    render(app(<Dashboard />, '/'))
    const perDay = await screen.findByText('Free each day')
    expect(plain(perDay.closest('dl')!.textContent)).toContain('$198.00')
    expect(screen.getByText('5 days left')).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Remove Rent' })).toBeTruthy()

    await userEvent.click(screen.getByRole('button', { name: 'Change' }))
    const dialog = await screen.findByRole('dialog')
    const amount = within(dialog).getByLabelText(/Expected/)
    await userEvent.clear(amount)
    await userEvent.type(amount, '1600')
    await userEvent.click(within(dialog).getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(requests.find((sent) => sent.method === 'PUT')?.body).toEqual({ on: '2026-12-05', amount: '1600', currency: 'USD' }))
  })

  it('draws months of money in and out on one scale, a month with nothing as a gap', async () => {
    signedIn(SCREEN)
    render(app(<Dashboard />, '/'))
    const spent = await screen.findByRole('img', { name: 'Spent each month' })
    const titles = [...spent.querySelectorAll('[title]')].map((bar) => bar.getAttribute('title'))
    expect(titles).toEqual(['Sep 2026: $0.00', 'Oct 2026: $700.00', 'Nov 2026: $1,800.00'])
    // Three letters under each column, so twelve fit a phone.
    expect(within(spent).getAllByText(/^[A-Z][a-z]{2}$/).map((label) => label.textContent)).toEqual(['Sep', 'Oct', 'Nov'])
    // A month that spent more than it earned says so in its sign.
    const november = screen.getByRole('cell', { name: 'Nov 2026' }).closest('tr')!
    expect(plain(november.textContent)).toContain('-$300.00')
  })

  it('gathers spending under the categories a person budgets at', async () => {
    signedIn(SCREEN)
    render(app(<Dashboard />, '/'))
    const heading = await screen.findByRole('heading', { name: 'Where it went' })
    const panel = heading.closest('div')!.parentElement!
    await waitFor(() => expect(within(panel).getAllByRole('listitem')).toHaveLength(2))
    const rows = within(panel).getAllByRole('listitem').map((row) => plain(row.textContent))
    // Rent first; Food is its groceries and its own money together.
    expect(rows[0]).toContain('Rent')
    expect(rows[1]).toContain('Food')
    expect(rows[1]).toContain('$100.00')
  })

  it('lists the accounts by kind, in the order they are kept', async () => {
    signedIn(SCREEN)
    render(app(<Dashboard />, '/'))
    await screen.findByRole('heading', { name: 'Accounts' })
    const kinds = screen.getAllByRole('heading', { level: 3 }).map((heading) => heading.textContent)
    expect(kinds).toEqual(['Cash', 'Bank account', 'Loan'])
    const wallet = screen.getByRole('link', { name: 'Wallet' }).closest('li')!
    expect(plain(wallet.textContent)).toContain('₲590,000')
    expect(plain(wallet.textContent)).toContain('$100.00')
  })
})
