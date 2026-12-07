/*
 * The server, as this application calls it.
 *
 * The session lives in an HttpOnly cookie that the page cannot read, which is
 * the point: a script injected into the page cannot steal it either. So every
 * call is same-origin, and the only way to know who is signed in is to ask
 * (`me`). In development Vite forwards `/api` to austeris - see
 * `vite.config.ts` - and in production the gateway serves this page itself.
 */
import type {
  Account,
  AccountBalances,
  Attachment,
  Balances,
  BatchAction,
  Bill,
  Cashflow,
  Batched,
  Category,
  Comparison,
  Counterparty,
  CounterpartyKind,
  Decimal,
  Entry,
  EntryFilter,
  EntryPatch,
  Exchange,
  CostMethod,
  Flow,
  Gains,
  Gaps,
  GroupBy,
  Identity,
  ImportDocument,
  DocumentState,
  Instrument,
  IsoDate,
  LatestPrice,
  MergedCounterparty,
  Module,
  NewAccount,
  NewBill,
  NewEntry,
  NewInstrument,
  NewPrice,
  Overview,
  PaydayBody,
  Place,
  PortfolioAccount,
  Position,
  PositionLots,
  Preview,
  QuickLine,
  RateInForce,
  Reading,
  Reconciliation,
  Recorded,
  Revision,
  SlipReading,
  Snapshot,
  SnapshotSummary,
  Tag,
  Template,
  Totals,
  Trade,
  TradeBody,
  TradeRevision,
  TradeTrash,
  Trash,
  Upload,
  Valuation,
  WorthHistory,
} from '@/lib/types'

/** A call the server answered with anything but success. */
export class ApiError extends Error {
  readonly status: number
  /** What went wrong as the server names it for a client to act on -
   * `entry.possible_duplicate`. Every austeris error carries one; it is
   * missing only when the answer did not come from austeris at all, a
   * proxy's error page. */
  readonly code: string | undefined
  /** The facts the server's sentence was written from, for writing it in
   * this interface's language. */
  readonly params: Record<string, unknown>

  constructor(status: number, message: string, code?: string, params: Record<string, unknown> = {}) {
    super(message)
    this.name = 'ApiError'
    this.status = status
    this.code = code
    this.params = params
  }

  /** Nobody is signed in, or the session has ended. */
  get isUnauthorized(): boolean {
    return this.status === 401
  }
}

async function request<T>(path: string, init: RequestInit = {}): Promise<T> {
  const response = await fetch(path, {
    ...init,
    credentials: 'same-origin',
    // A string body is JSON; a file is sent as it is, under the type its call
    // gives it.
    headers: { ...(typeof init.body === 'string' ? { 'Content-Type': 'application/json' } : {}), ...init.headers },
  })
  if (!response.ok) {
    const { message, code, params } = await reason(response)
    throw new ApiError(response.status, message, code, params)
  }
  // Read as text first: signing in answers 200 with the cookie and may carry
  // no body at all, which `response.json()` would turn into a failure of a
  // call that succeeded.
  const text = await response.text()
  return (text === '' ? undefined : JSON.parse(text)) as T
}

/** What the server said went wrong.
 *
 * Every austeris endpoint answers a failure with `{ status, error, message }`,
 * and `message` is the sentence written for a person - "you have no category
 * called `food`; create it first" - while `error` is only the status' name.
 * Every error also carries a `code` and its `params`. Anything else (a proxy's
 * error page, say) falls back to the status text, with no code. */
async function reason(response: Response): Promise<{ message: string; code?: string; params?: Record<string, unknown> }> {
  const fallback = response.statusText || `HTTP ${response.status}`
  try {
    const body = (await response.json()) as { message?: unknown; error?: unknown; code?: unknown; params?: unknown }
    const message =
      typeof body.message === 'string' && body.message !== '' ? body.message : typeof body.error === 'string' ? body.error : fallback
    const code = typeof body.code === 'string' ? body.code : undefined
    const params = body.params !== null && typeof body.params === 'object' ? (body.params as Record<string, unknown>) : undefined
    return { message, code, params }
  } catch {
    // Not JSON. The status says enough.
    return { message: fallback }
  }
}

const json = (method: string, body: unknown): RequestInit => ({ method, body: JSON.stringify(body) })

/** A query string from the fields that are set; empty ones are left out
 * rather than sent as `?tag=`, which the server would read as "no tag". */
export function query(params: Record<string, string | number | undefined>): string {
  const search = new URLSearchParams()
  for (const [key, value] of Object.entries(params)) {
    if (value !== undefined && value !== '') search.set(key, String(value))
  }
  const text = search.toString()
  return text === '' ? '' : `?${text}`
}

const LEDGER = '/api/v1/ledger'
const IMPORTS = '/api/v1/imports'
const MARKET = '/api/v1/market'
const PORTFOLIO = '/api/v1/portfolio'
const DASHBOARD = '/api/v1/dashboard'

/** A file sent as it is; the server reads what it is from its bytes. */
const file = (body: File): RequestInit => ({ method: 'POST', body, headers: { 'Content-Type': 'application/octet-stream' } })

/** Where a file's bytes are read from: an image's `src`, a link's `href`. The
 * session cookie goes with it, as with every call. */
export function attachmentUrl(id: string): string {
  return `${LEDGER}/attachments/${id}/content`
}

export const api = {
  me: () => request<Identity>('/api/v1/auth/me'),
  signIn: (email: string, password: string) => request<void>('/api/v1/auth/login', json('POST', { email, password })),
  signOut: () => request<void>('/api/v1/auth/logout', { method: 'POST' }),

  accounts: () => request<Account[]>(`${LEDGER}/accounts`),
  createAccount: (account: NewAccount) => request<Account>(`${LEDGER}/accounts`, json('POST', account)),
  setClosed: (id: string, closed: boolean) => request<Account>(`${LEDGER}/accounts/${id}/close`, json('POST', { closed })),
  balances: (currency?: string) => request<Balances>(`${LEDGER}/balances${query({ currency })}`),
  /** Every account, open and closed, each once, in the order they are kept. */
  orderAccounts: (ids: string[]) => request<void>(`${LEDGER}/accounts/order`, json('PUT', { ids })),
  /** What the account held at the end of the day, as its bank says; a
   * difference from the books is posted that day. */
  reconcile: (accountId: string, balance: Decimal, on: IsoDate) =>
    request<Reconciliation>(`${LEDGER}/accounts/${accountId}/reconciliations`, json('POST', { balance, on })),
  reconciliations: (accountId: string) => request<Reconciliation[]>(`${LEDGER}/accounts/${accountId}/reconciliations`),
  /** Takes it back, its difference to the trash with it. */
  deleteReconciliation: (id: string) => request<void>(`${LEDGER}/reconciliations/${id}`, { method: 'DELETE' }),
  /** The account's posted balance at the end of each day. */
  accountBalances: (accountId: string, from: IsoDate, to: IsoDate) =>
    request<AccountBalances>(`${LEDGER}/accounts/${accountId}/balances${query({ from, to })}`),
  /** The days nothing at all was recorded on. */
  gaps: (from: IsoDate, to: IsoDate) => request<Gaps>(`${LEDGER}/gaps${query({ from, to })}`),
  /** What money went on, gathered - and in one currency, at each line's day's rate. */
  totals: (by: GroupBy, from?: IsoDate, to?: IsoDate, currency?: string) =>
    request<Totals>(`${LEDGER}/totals${query({ by, from, to, currency })}`),
  /** Money coming and going, month by month. */
  cashflow: (from?: IsoDate, to?: IsoDate, currency?: string) => request<Cashflow>(`${LEDGER}/cashflow${query({ from, to, currency })}`),

  categories: () => request<Category[]>(`${LEDGER}/categories`),
  createCategory: (name: string, flow: Flow) => request<Category>(`${LEDGER}/categories`, json('POST', { name, flow })),
  counterparties: () => request<Counterparty[]>(`${LEDGER}/counterparties`),
  createCounterparty: (name: string, defaultCategory?: string, kind?: CounterpartyKind) =>
    request<Counterparty>(
      `${LEDGER}/counterparties`,
      json('POST', { name, default_category_id: defaultCategory ?? null, kind: kind ?? null }),
    ),
  /** Merges a counterparty into another: its entries and buttons name the
   * other, and the way it was typed finds the other from now on. */
  mergeCounterparty: (id: string, into: string) =>
    request<MergedCounterparty>(`${LEDGER}/counterparties/${id}/merge`, json('POST', { into })),
  places: () => request<Place[]>(`${LEDGER}/places`),
  tags: () => request<Tag[]>(`${LEDGER}/tags`),

  entries: (filter: EntryFilter, limit: number, offset: number) =>
    request<Entry[]>(`${LEDGER}/entries${query({ ...filter, unsorted: filter.unsorted ? 'true' : undefined, limit, offset })}`),
  entry: (id: string) => request<Entry>(`${LEDGER}/entries/${id}`),
  /** How many drafts there are: entries with money not sorted yet. */
  unsorted: () => request<{ count: number }>(`${LEDGER}/entries/unsorted`),
  /** One change to many entries, all of it or none of it. */
  batch: (ids: string[], action: BatchAction) => request<Batched>(`${LEDGER}/entries/batch`, json('POST', { ids, ...action })),
  createEntry: (entry: NewEntry) => request<Entry>(`${LEDGER}/entries`, json('POST', entry)),
  quick: (line: QuickLine) => request<Recorded>(`${LEDGER}/entries/quick`, json('POST', line)),
  preview: (line: QuickLine, signal?: AbortSignal) =>
    request<Preview>(`${LEDGER}/entries/quick/preview`, { ...json('POST', line), signal }),
  repeat: (id: string, occurredOn: IsoDate, allowDuplicate = false) =>
    request<Recorded>(`${LEDGER}/entries/${id}/repeat`, json('POST', { occurred_on: occurredOn, allow_duplicate: allowDuplicate })),
  updateEntry: (id: string, patch: EntryPatch) => request<Entry>(`${LEDGER}/entries/${id}`, json('PATCH', patch)),
  clearEntry: (id: string, on?: IsoDate, amount?: string) =>
    request<Entry>(`${LEDGER}/entries/${id}/clear`, json('POST', { on: on ?? null, amount: amount ?? null })),
  /** To the trash: `restoreEntry` brings it back for thirty days. */
  deleteEntry: (id: string) => request<void>(`${LEDGER}/entries/${id}`, { method: 'DELETE' }),
  history: (id: string) => request<Revision[]>(`${LEDGER}/entries/${id}/history`),

  /** The file goes as it is; the server reads what it is from its bytes. */
  attach: (entryId: string, file: File) =>
    request<Attachment>(`${LEDGER}/entries/${entryId}/attachments${query({ name: file.name })}`, {
      method: 'POST',
      body: file,
      headers: { 'Content-Type': 'application/octet-stream' },
    }),
  /** To the trash, like an entry. */
  removeAttachment: (id: string) => request<void>(`${LEDGER}/attachments/${id}`, { method: 'DELETE' }),

  trash: () => request<Trash>(`${LEDGER}/trash`),
  restoreEntry: (id: string) => request<Entry>(`${LEDGER}/trash/entries/${id}/restore`, { method: 'POST' }),
  eraseEntry: (id: string) => request<void>(`${LEDGER}/trash/entries/${id}`, { method: 'DELETE' }),
  restoreAttachment: (id: string) => request<Attachment>(`${LEDGER}/trash/attachments/${id}/restore`, { method: 'POST' }),
  eraseAttachment: (id: string) => request<void>(`${LEDGER}/trash/attachments/${id}`, { method: 'DELETE' }),
  emptyTrash: () => request<void>(`${LEDGER}/trash`, { method: 'DELETE' }),
  exchange: (exchange: Exchange) => request<Recorded>(`${LEDGER}/exchanges`, json('POST', exchange)),

  templates: () => request<Template[]>(`${LEDGER}/templates`),
  createTemplate: (entryId: string, name: string, askAmount: boolean) =>
    request<Template>(`${LEDGER}/templates`, json('POST', { entry_id: entryId, name, ask_amount: askAmount })),
  /** `amount: null` makes it ask each time; a field left out stays. */
  updateTemplate: (id: string, patch: { name?: string; amount?: Decimal | null }) =>
    request<Template>(`${LEDGER}/templates/${id}`, json('PATCH', patch)),
  orderTemplates: (ids: string[]) => request<void>(`${LEDGER}/templates/order`, json('PUT', { ids })),
  deleteTemplate: (id: string) => request<void>(`${LEDGER}/templates/${id}`, { method: 'DELETE' }),
  recordTemplate: (id: string, occurredOn: IsoDate, amount?: Decimal, allowDuplicate = false) =>
    request<Recorded>(
      `${LEDGER}/templates/${id}/use`,
      json('POST', { occurred_on: occurredOn, amount: amount ?? null, allow_duplicate: allowDuplicate }),
    ),

  overview: () => request<Overview>(DASHBOARD),
  worthHistory: (from?: IsoDate, to?: IsoDate) => request<WorthHistory>(`${DASHBOARD}/worth${query({ from, to })}`),
  reading: () => request<Reading>(`${DASHBOARD}/currency`),
  /** The currency every total is added up in; the history is worked out again in it. */
  chooseCurrency: (currency: string) => request<Reading>(`${DASHBOARD}/currency`, json('PUT', { currency })),
  /** Today's visit; answers the last day before it. */
  visit: () => request<{ previous: IsoDate | null }>(`${DASHBOARD}/visits`, { method: 'POST' }),
  setPayday: (payday: PaydayBody) => request<void>(`${DASHBOARD}/payday`, json('PUT', payday)),
  forgetPayday: () => request<void>(`${DASHBOARD}/payday`, { method: 'DELETE' }),
  addBill: (bill: NewBill) => request<Bill>(`${DASHBOARD}/payday/bills`, json('POST', bill)),
  removeBill: (id: string) => request<void>(`${DASHBOARD}/payday/bills/${id}`, { method: 'DELETE' }),

  rateAt: (base: string, quote: string, on?: IsoDate) =>
    request<RateInForce>(`${LEDGER}/rates/at${query({ base, quote, on })}`),

  /** Which modules this installation runs. */
  modules: () => request<{ modules: Module[] }>('/api/v1/modules'),

  documents: (state?: DocumentState) => request<ImportDocument[]>(`${IMPORTS}/documents${query({ state, limit: 100 })}`),
  /** A receipt's file, read into the books - or kept waiting for what it
   * does not say. */
  upload: (body: File, account?: string) => request<Upload>(`${IMPORTS}/documents${query({ name: body.name, account })}`, file(body)),
  /** What a waiting document waited for; left out stays as said before. */
  bookDocument: (id: string, accountId?: string, categoryId?: string) =>
    request<ImportDocument>(`${IMPORTS}/documents/${id}/book`, json('POST', { account_id: accountId ?? null, category_id: categoryId ?? null })),
  dismissDocument: (id: string) => request<void>(`${IMPORTS}/documents/${id}`, { method: 'DELETE' }),
  /** A photo of an exchange office's slip, read on the server. */
  readSlip: (photo: File) => request<SlipReading>(`${IMPORTS}/slips`, file(photo)),

  instruments: () => request<Instrument[]>(`${MARKET}/instruments`),
  createInstrument: (instrument: NewInstrument) => request<Instrument>(`${MARKET}/instruments`, json('POST', instrument)),
  /** The latest price of every instrument, in a currency. */
  prices: (currency: string) => request<LatestPrice[]>(`${MARKET}/prices${query({ currency })}`),
  /** A price said by hand: the newest is the latest, whoever said it. */
  recordPrice: (id: string, price: NewPrice) => request<LatestPrice>(`${MARKET}/instruments/${id}/prices`, json('POST', price)),

  trades: () => request<Trade[]>(`${PORTFOLIO}/trades${query({ limit: 500 })}`),
  /** A trade, and its money booked with it. */
  createTrade: (trade: TradeBody) => request<Trade>(`${PORTFOLIO}/trades`, json('POST', trade)),
  /** What a trade is now - every field - and its money restated. */
  replaceTrade: (id: string, trade: TradeBody) => request<Trade>(`${PORTFOLIO}/trades/${id}`, json('PUT', trade)),
  /** The trade, and its money taken back out of the books. */
  deleteTrade: (id: string) => request<void>(`${PORTFOLIO}/trades/${id}`, { method: 'DELETE' }),
  tradeHistory: (id: string) => request<TradeRevision[]>(`${PORTFOLIO}/trades/${id}/history`),
  tradeTrash: () => request<TradeTrash>(`${PORTFOLIO}/trash`),
  /** Back from the trash, with its money booked again. */
  restoreTrade: (id: string) => request<Trade>(`${PORTFOLIO}/trash/trades/${id}/restore`, { method: 'POST' }),
  eraseTrade: (id: string) => request<void>(`${PORTFOLIO}/trash/trades/${id}`, { method: 'DELETE' }),
  emptyTradeTrash: () => request<void>(`${PORTFOLIO}/trash`, { method: 'DELETE' }),
  positions: (on?: IsoDate) => request<Position[]>(`${PORTFOLIO}/positions${query({ on })}`),
  /** Each broker's and wallet's account, and how it counts its lots. */
  portfolioAccounts: () => request<PortfolioAccount[]>(`${PORTFOLIO}/accounts`),
  /** How an account's sales pick their lots: every gain on it is counted
   * again this way. */
  setCostMethod: (id: string, method: CostMethod) => request<PortfolioAccount>(`${PORTFOLIO}/accounts/${id}`, json('PUT', { cost_method: method })),
  /** Every position and its lots, the oldest first. */
  lots: () => request<PositionLots[]>(`${PORTFOLIO}/lots`),
  /** What the sales of a period gained, in a currency. */
  gains: (from: IsoDate, to: IsoDate, currency: string) => request<Gains>(`${PORTFOLIO}/gains${query({ from, to, currency })}`),
  /** What every broker's and wallet's account holds, worth what, in a currency. */
  value: (currency: string, on?: IsoDate) => request<Valuation>(`${PORTFOLIO}/value${query({ currency, on })}`),
  snapshots: () => request<SnapshotSummary[]>(`${PORTFOLIO}/snapshots`),
  takeSnapshot: (currency: string, note: string, on?: IsoDate) =>
    request<Snapshot>(`${PORTFOLIO}/snapshots`, json('POST', { currency, note, on: on ?? null })),
  /** A snapshot beside now - or beside another snapshot. */
  snapshot: (id: string, against?: string) => request<Comparison>(`${PORTFOLIO}/snapshots/${id}${query({ against })}`),
  deleteSnapshot: (id: string) => request<void>(`${PORTFOLIO}/snapshots/${id}`, { method: 'DELETE' }),
}
