import { describe, expect, it } from 'vitest'
import { accountMoved, daysBefore, groupedByKind, groupMoved, monthEnd, monthStart, spentByRoot } from '@/lib/dashboard'
import type { Account, Category, Totals } from '@/lib/types'

const account = (id: string, kind: Account['kind'], closed = false): Account => ({
  id,
  kind,
  name: id,
  currency: 'USD',
  opening_balance: '0',
  closed_at: closed ? '2026-01-01T00:00:00Z' : null,
})

// As the ledger lists them: in their order, the closed ones last.
const ACCOUNTS = [account('cold', 'crypto_wallet'), account('wallet', 'cash'), account('hot', 'crypto_wallet'), account('purse', 'cash'), account('old', 'bank', true)]

describe('the order of accounts', () => {
  it('groups by kind where each kind first stands, leaving the closed out', () => {
    const groups = groupedByKind(ACCOUNTS)
    expect(groups.map((group) => [group.kind, group.accounts.map((each) => each.id)])).toEqual([
      ['crypto_wallet', ['cold', 'hot']],
      ['cash', ['wallet', 'purse']],
    ])
  })

  it('moves an account past its neighbour in its group, and sends every account', () => {
    expect(accountMoved(ACCOUNTS, 'hot', -1)).toEqual(['hot', 'cold', 'wallet', 'purse', 'old'])
    // The first of a group goes nowhere further up.
    expect(accountMoved(ACCOUNTS, 'cold', -1)).toEqual(['cold', 'hot', 'wallet', 'purse', 'old'])
  })

  it('moves a whole group past the one beside it', () => {
    expect(groupMoved(ACCOUNTS, 'cash', -1)).toEqual(['wallet', 'purse', 'cold', 'hot', 'old'])
    expect(groupMoved(ACCOUNTS, 'cash', 1)).toEqual(['cold', 'hot', 'wallet', 'purse', 'old'])
  })
})

describe('where money went', () => {
  const categories: Category[] = [
    { id: 'food', parent_id: null, flow: 'expense', name: 'Food' },
    { id: 'groceries', parent_id: 'food', flow: 'expense', name: 'Groceries' },
    { id: 'cafe', parent_id: 'food', flow: 'expense', name: 'Cafe' },
    { id: 'rent', parent_id: null, flow: 'expense', name: 'Rent' },
  ]
  const group = (id: string | null, name: string | null, spent: string) => ({
    id,
    name,
    amounts: [],
    converted: { currency: 'USD', spent, earned: '0' },
  })

  it('counts a child under its root, biggest first, and keeps what is not sorted', () => {
    const totals: Totals = {
      by: 'category',
      groups: [group('groceries', 'Groceries', '300'), group('cafe', 'Cafe', '150.5'), group('rent', 'Rent', '400'), group(null, null, '20'), group('food', 'Food', '0')],
    }
    expect(spentByRoot(totals, categories)).toEqual([
      { key: 'food', name: 'Food', amount: '450.5' },
      { key: 'rent', name: 'Rent', amount: '400' },
      { key: '', name: null, amount: '20' },
    ])
  })
})

describe('days', () => {
  it('counts back and to the edges of months, across a year', () => {
    expect(daysBefore('2026-03-01', 1)).toBe('2026-02-28')
    expect(daysBefore('2026-11-30', -1)).toBe('2026-12-01')
    expect(monthStart('2026-01-15', 1)).toBe('2025-12-01')
    expect(monthStart('2026-11-30', 11)).toBe('2025-12-01')
    expect(monthEnd('2024-02-10')).toBe('2024-02-29')
  })
})
