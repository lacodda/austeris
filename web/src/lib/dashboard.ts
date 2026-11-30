import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { api } from '@/lib/api'
import { sum } from '@/lib/decimal'
import { keys as ledgerKeys } from '@/lib/ledger'
import type { Account, AccountKind, Category, Decimal, GroupBy, IsoDate, Totals } from '@/lib/types'

/*
 * The first screen, as it reads the dashboard and the ledger.
 *
 * Every key starts with `ledger`, as the books' do: a write anywhere in the
 * books - an entry, an exchange, a trade - moves what a person is worth, and
 * the one rule "refetch what is on screen after any write" covers this
 * screen too, without a second list of which writes touch it.
 */

export const keys = {
  overview: ['ledger', 'dashboard', 'overview'] as const,
  history: (from: IsoDate) => ['ledger', 'dashboard', 'history', from] as const,
  reading: ['ledger', 'dashboard', 'reading'] as const,
  cashflow: (currency: string | undefined) => ['ledger', 'cashflow', currency ?? null] as const,
  totals: (by: GroupBy, from: IsoDate, to: IsoDate, currency: string | undefined) => ['ledger', 'totals', by, from, to, currency ?? null] as const,
}

export const useOverview = () => useQuery({ queryKey: keys.overview, queryFn: api.overview })
export const useWorthHistory = (from: IsoDate) => useQuery({ queryKey: keys.history(from), queryFn: () => api.worthHistory(from) })
export const useReading = () => useQuery({ queryKey: keys.reading, queryFn: api.reading })
export const useCashflow = (currency: string | undefined) =>
  useQuery({ queryKey: keys.cashflow(currency), queryFn: () => api.cashflow(undefined, undefined, currency), enabled: currency !== undefined })
export const useTotals = (by: GroupBy, from: IsoDate, to: IsoDate, currency: string | undefined) =>
  useQuery({ queryKey: keys.totals(by, from, to, currency), queryFn: () => api.totals(by, from, to, currency), enabled: currency !== undefined })

/** Chooses the currency every total is added up in: everything on screen is
 * read again in it. */
export function useChooseCurrency() {
  const queries = useQueryClient()
  return useMutation({
    mutationFn: (currency: string) => api.chooseCurrency(currency),
    onSettled: () => queries.invalidateQueries({ queryKey: ledgerKeys.all }),
  })
}

/** A day `days` before `day`, both `YYYY-MM-DD`. */
export function daysBefore(day: IsoDate, days: number): IsoDate {
  const date = new Date(`${day}T00:00:00Z`)
  date.setUTCDate(date.getUTCDate() - days)
  return date.toISOString().slice(0, 10)
}

/** The first day of the month `months` before the one `day` is in. */
export function monthStart(day: IsoDate, months = 0): IsoDate {
  const date = new Date(`${day.slice(0, 7)}-01T00:00:00Z`)
  date.setUTCMonth(date.getUTCMonth() - months)
  return date.toISOString().slice(0, 10)
}

/** The last day of the month `day` is in. */
export function monthEnd(day: IsoDate): IsoDate {
  const date = new Date(`${day.slice(0, 7)}-01T00:00:00Z`)
  date.setUTCMonth(date.getUTCMonth() + 1)
  date.setUTCDate(0)
  return date.toISOString().slice(0, 10)
}

/** What a set of totals spent and earned in its one currency, and which
 * currencies it could not convert. */
export function flowOf(totals: Totals | undefined): { spent: Decimal; earned: Decimal; unconverted: string[] } {
  const groups = totals?.groups ?? []
  const unconverted = [...new Set(groups.flatMap((group) => group.converted?.unconverted ?? []))].sort()
  return {
    spent: sum(groups.map((group) => group.converted?.spent ?? '0')),
    earned: sum(groups.map((group) => group.converted?.earned ?? '0')),
    unconverted,
  }
}

/** One row of what money went on. */
export interface Share {
  key: string
  /** The category or tag; `null` for the money that names none. */
  name: string | null
  amount: Decimal
}

/**
 * What was spent, by top-level category: a child's money counted under the
 * root it sits in, so "Food" is groceries and eating out together and the
 * list reads at the level a person budgets at. Biggest first; nothing spent,
 * nothing listed.
 */
export function spentByRoot(totals: Totals | undefined, categories: readonly Category[] | undefined): Share[] {
  const byId = new Map((categories ?? []).map((category) => [category.id, category]))
  const rootOf = (id: string): Category | undefined => {
    let at = byId.get(id)
    for (let depth = 0; at?.parent_id && depth <= byId.size; depth += 1) at = byId.get(at.parent_id)
    return at
  }
  const shares = new Map<string, Share>()
  for (const group of totals?.groups ?? []) {
    const spent = group.converted?.spent ?? '0'
    if (Number(spent) <= 0) continue
    const root = group.id ? rootOf(group.id) : undefined
    const key = root?.id ?? group.id ?? ''
    const known = shares.get(key)
    shares.set(key, {
      key,
      name: root?.name ?? group.name ?? null,
      amount: known ? sum([known.amount, spent]) : spent,
    })
  }
  return [...shares.values()].sort((a, b) => Number(b.amount) - Number(a.amount))
}

/** What was spent, by tag, biggest first. An entry with two tags counts under
 * both, so the rows add up to more than was spent. */
export function spentByTag(totals: Totals | undefined): Share[] {
  return (totals?.groups ?? [])
    .map((group) => ({ key: group.id ?? '', name: group.name ?? null, amount: group.converted?.spent ?? '0' }))
    .filter((share) => Number(share.amount) > 0)
    .sort((a, b) => Number(b.amount) - Number(a.amount))
}

/** The open accounts by kind, each kind where its first account stands in the
 * order they are kept - the same grouping the dashboard draws. */
export function groupedByKind(accounts: readonly Account[]): { kind: AccountKind; accounts: Account[] }[] {
  const groups: { kind: AccountKind; accounts: Account[] }[] = []
  for (const account of accounts) {
    if (account.closed_at) continue
    const group = groups.find((each) => each.kind === account.kind)
    if (group) group.accounts.push(account)
    else groups.push({ kind: account.kind, accounts: [account] })
  }
  return groups
}

/** Every account's id in an order: the open ones by group, then the closed
 * ones as they were. What the ledger takes as a whole. */
function orderOf(groups: { accounts: Account[] }[], accounts: readonly Account[]): string[] {
  return [...groups.flatMap((group) => group.accounts.map((account) => account.id)), ...accounts.filter((account) => account.closed_at).map((account) => account.id)]
}

/** The order with one account moved past its neighbour in its group. */
export function accountMoved(accounts: readonly Account[], id: string, by: -1 | 1): string[] {
  const groups = groupedByKind(accounts)
  for (const group of groups) {
    const at = group.accounts.findIndex((account) => account.id === id)
    const other = at + by
    if (at >= 0 && other >= 0 && other < group.accounts.length) {
      ;[group.accounts[at], group.accounts[other]] = [group.accounts[other] as Account, group.accounts[at] as Account]
    }
  }
  return orderOf(groups, accounts)
}

/** The order with one group moved past its neighbour. */
export function groupMoved(accounts: readonly Account[], kind: AccountKind, by: -1 | 1): string[] {
  const groups = groupedByKind(accounts)
  const at = groups.findIndex((group) => group.kind === kind)
  const other = at + by
  if (at >= 0 && other >= 0 && other < groups.length) {
    ;[groups[at], groups[other]] = [groups[other]!, groups[at]!]
  }
  return orderOf(groups, accounts)
}
