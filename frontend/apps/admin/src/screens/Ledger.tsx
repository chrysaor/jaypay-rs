import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { readForm } from '@jaypay/ui/form'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { Pager, PastLastPage } from '@jaypay/ui/Pager'
import { pageOf, rowsOfPage } from '@jaypay/ui/pages'
import { entryNotPostedReasons, wordsOf } from '@jaypay/ui/words'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState, type ReactNode } from 'react'
import { useSearchParams } from 'react-router'
import {
  closeEntryNotPosted,
  findEntriesNotPosted,
  findOpenHolds,
  findOpenItems,
  findReconciliation,
  holdAccountTypes,
  openItemAccounts,
  recountAccountBalance,
  recountWalletReserved,
  releaseHold,
  type EntryNotPosted,
  type Evidence,
  type HoldAccountType,
  type OpenHold,
  type OpenItemAccount,
  type Reconciliation,
} from '../api/ledger'
import { reasonCodes, type ReasonCode } from '../api/remittanceReview'
import { useAccess } from '../permissions'

const views = {
  holds: 'Open holds',
  'not-posted': 'Entries not posted',
  'open-items': 'Open items',
  reconciliation: 'Reconciliation',
} as const

type View = keyof typeof views

function viewOf(value: string | null): View {
  return value !== null && value in views ? (value as View) : 'holds'
}

function formatAge(seconds: number) {
  if (seconds < 60) return `${String(seconds)} s`
  if (seconds < 3600) return `${String(Math.floor(seconds / 60))} min`
  if (seconds < 86400) return `${String(Math.floor(seconds / 3600))} h`
  return `${String(Math.floor(seconds / 86400))} d`
}

function EvidenceForm({
  subject,
  action,
  busy,
  onSend,
  onCancel,
}: {
  subject: string
  action: string
  busy: boolean
  onSend: (evidence: Evidence) => void
  onCancel: () => void
}) {
  const [reasonCode, setReasonCode] = useState<ReasonCode>('SYSTEM_FAULT')
  const [reason, setReason] = useState('')
  const [reference, setReference] = useState('')
  return (
    <form
      className="card stack"
      onSubmit={(event) => {
        event.preventDefault()
        onSend({ reasonCode, reason: reason.trim(), reference: reference.trim() })
      }}
    >
      <label>
        Reason code for {subject}
        <select
          value={reasonCode}
          onChange={(event) => {
            setReasonCode(event.target.value as ReasonCode)
          }}
        >
          {Object.entries(reasonCodes).map(([code, label]) => (
            <option key={code} value={code}>
              {label}
            </option>
          ))}
        </select>
      </label>
      <label>
        Reason for {subject}
        <input
          value={reason}
          maxLength={1000}
          onChange={(event) => {
            setReason(event.target.value)
          }}
        />
      </label>
      <label>
        Evidence for {subject}
        <input
          value={reference}
          maxLength={200}
          onChange={(event) => {
            setReference(event.target.value)
          }}
        />
      </label>
      <div className="toolbar">
        <button className="primary" disabled={busy || reason.trim() === ''}>
          {action}
        </button>
        <button type="button" onClick={onCancel}>
          Cancel
        </button>
      </div>
    </form>
  )
}

function Done({ children }: { children: ReactNode }) {
  return (
    <p className="notice notice-success" role="status">
      {children}
    </p>
  )
}

function usePage() {
  const [params, setParams] = useSearchParams()
  const page = pageOf(params.get('page'))
  const open = (nextPage: number) => {
    const next = new URLSearchParams(params)
    if (nextPage > 1) next.set('page', String(nextPage))
    else next.delete('page')
    setParams(next)
  }
  return { params, setParams, page, open }
}

function Paged<Row>({ rows, children }: { rows: Row[]; children: (shown: Row[]) => ReactNode }) {
  const { page, open } = usePage()
  const shown = rowsOfPage(rows, page)
  if (rows.length > 0 && shown.length === 0) return <PastLastPage page={page} total={rows.length} onOpen={open} />
  return (
    <>
      {children(shown)}
      <Pager page={page} total={rows.length} onOpen={open} />
    </>
  )
}

function Holds() {
  const { editMembers: acts } = useAccess()
  const queryClient = useQueryClient()
  const { params, setParams } = usePage()
  const type = params.get('type')
  const accountType = type !== null && type in holdAccountTypes ? (type as HoldAccountType) : null
  const owner = params.get('owner') ?? ''
  const holds = useQuery({
    queryKey: ['ledger', 'open-holds', accountType, owner],
    queryFn: () => findOpenHolds(accountType, owner),
  })
  const [acting, setActing] = useState<OpenHold | null>(null)
  const [evidence, setEvidence] = useState<Evidence | null>(null)
  const release = useMutation({
    mutationFn: releaseHold,
    onSuccess: () => {
      setActing(null)
      void queryClient.invalidateQueries({ queryKey: ['ledger'] })
    },
  })
  const recount = useMutation({
    mutationFn: recountWalletReserved,
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ['ledger'] })
    },
  })
  const short = (release.error as { code?: string } | null)?.code === 'RESERVED_LESS_THAN_THE_HOLD'
  const rows = holds.data?.holds ?? []
  return (
    <>
      <p className="summary">
        Holds set money aside for a payment or a payout until their service captures or releases them. A hold past its
        time that no round expired can be released by an operator; nothing moves in the ledger.
      </p>
      <form
        className="toolbar"
        onSubmit={(event) => {
          const form = readForm(event)
          const nextType = form.text('type')
          const nextOwner = form.text('owner')
          setParams({ ...(nextType ? { type: nextType } : {}), ...(nextOwner ? { owner: nextOwner } : {}) })
        }}
      >
        <label>
          Account
          <select name="type" defaultValue={accountType ?? ''} key={accountType ?? ''}>
            <option value="">Every account</option>
            {Object.entries(holdAccountTypes).map(([code, label]) => (
              <option key={code} value={code}>
                {label}
              </option>
            ))}
          </select>
        </label>
        <label className="grow">
          Member or merchant ID
          <input name="owner" defaultValue={owner} key={owner} inputMode="numeric" />
        </label>
        <button className="primary" disabled={holds.isFetching}>
          Filter
        </button>
      </form>
      {holds.isPending ? <p className="muted">Loading...</p> : null}
      <ErrorNotice error={holds.error} />
      {holds.data?.more ? (
        <p className="notice notice-info">More holds are open than the 200 listed. Filter by an account to see the rest.</p>
      ) : null}
      {release.data ? <Done>The hold {release.data.holdKey} is released.</Done> : null}
      {recount.data ? (
        <Done>
          Wallet {recount.data.membershipId} reserves {formatWon(recount.data.reservedAfter)}, was{' '}
          {formatWon(recount.data.reservedBefore)}. Release the hold again.
        </Done>
      ) : null}
      <ErrorNotice error={recount.error} />
      {acting ? (
        <>
          <ErrorNotice error={release.error} />
          {short && acting.accountType === 'WALLET' && evidence ? (
            <button
              type="button"
              disabled={recount.isPending}
              onClick={() => {
                recount.mutate({ membershipId: acting.accountOwner, ...evidence })
              }}
            >
              Count wallet {acting.accountOwner} again
            </button>
          ) : null}
          <EvidenceForm
            key={acting.holdKey}
            subject={acting.holdKey}
            action="Release the hold"
            busy={release.isPending}
            onSend={(sent) => {
              setEvidence(sent)
              recount.reset()
              release.mutate({ holdKey: acting.holdKey, ...sent })
            }}
            onCancel={() => {
              setActing(null)
              release.reset()
            }}
          />
        </>
      ) : null}
      {holds.data && rows.length === 0 ? <p className="empty">No hold is open.</p> : null}
      <Paged rows={rows}>
        {(shown) =>
          shown.length > 0 ? (
            <div className="table-scroll">
              <table>
                <thead>
                  <tr>
                    <th>Hold</th>
                    <th>State</th>
                    <th>Account</th>
                    <th>Remaining</th>
                    <th>Expires</th>
                    <th>Opened</th>
                    {acts ? <th>Action</th> : null}
                  </tr>
                </thead>
                <tbody>
                  {shown.map((hold) => (
                    <tr key={hold.holdKey}>
                      <td>{hold.holdKey} </td>
                      <td>
                        {hold.pastItsTime ? (
                          <span className="badge badge-warn">Past its time</span>
                        ) : (
                          <span className="badge badge-off">Open</span>
                        )}
                      </td>
                      <td>
                        {wordsOf(holdAccountTypes, hold.accountType)} {hold.accountOwner}
                      </td>
                      <td>
                        <span>{formatWon(hold.remaining)}</span>
                        <div className="muted">of {formatWon(hold.authorized)}</div>
                      </td>
                      <td>{formatDateTime(hold.expiresAt)}</td>
                      <td>
                        <span>{formatDateTime(hold.openedAt)}</span>
                        <div className="muted">{hold.openedBy}</div>
                      </td>
                      {acts ? (
                        <td>
                          {hold.pastItsTime ? (
                            <button
                              type="button"
                              aria-label={`Release ${hold.holdKey}`}
                              onClick={() => {
                                release.reset()
                                recount.reset()
                                setActing(hold)
                              }}
                            >
                              Release
                            </button>
                          ) : null}
                        </td>
                      ) : null}
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          ) : null
        }
      </Paged>
    </>
  )
}

function NotPosted() {
  const { editMembers: acts } = useAccess()
  const queryClient = useQueryClient()
  const entries = useQuery({ queryKey: ['ledger', 'entries-not-posted'], queryFn: findEntriesNotPosted })
  const [acting, setActing] = useState<EntryNotPosted | null>(null)
  const close = useMutation({
    mutationFn: closeEntryNotPosted,
    onSuccess: () => {
      setActing(null)
      void queryClient.invalidateQueries({ queryKey: ['ledger'] })
    },
  })
  const rows = entries.data?.entries ?? []
  const closed = close.data ? rows.find((row) => row.defectId === close.data.defectId) : undefined
  return (
    <>
      <p className="summary">
        Entries the code built that the ledger could not record. Each is a defect: nothing was recorded, and the same
        request fails the same way until the code is fixed. Close one once the defect is fixed and what it stood for is
        settled. See the runbook <code>entry-not-posted</code>.
      </p>
      {entries.isPending ? <p className="muted">Loading...</p> : null}
      <ErrorNotice error={entries.error} />
      {entries.data?.more ? (
        <p className="notice notice-info">More entries wait than the 200 listed. Close the ones that are done to see the rest.</p>
      ) : null}
      {close.data ? <Done>The entry {closed?.entryKey ?? `#${String(close.data.defectId)}`} is closed.</Done> : null}
      {acting ? (
        <>
          <ErrorNotice error={close.error} />
          <EvidenceForm
            key={acting.defectId}
            subject={acting.entryKey}
            action="Close the entry"
            busy={close.isPending}
            onSend={(evidence) => {
              close.mutate({ defectId: acting.defectId, ...evidence })
            }}
            onCancel={() => {
              setActing(null)
              close.reset()
            }}
          />
        </>
      ) : null}
      {entries.data && rows.length === 0 ? <p className="empty">Every entry the code built was recorded.</p> : null}
      <Paged rows={rows}>
        {(shown) =>
          shown.length > 0 ? (
            <div className="table-scroll">
              <table>
                <thead>
                  <tr>
                    <th>Entry</th>
                    <th>Why</th>
                    <th>Met at</th>
                    <th>Times</th>
                    <th>First</th>
                    <th>Last</th>
                    {acts ? <th>Action</th> : null}
                  </tr>
                </thead>
                <tbody>
                  {shown.map((entry) => (
                    <tr key={entry.defectId}>
                      <td>{entry.entryKey}</td>
                      <td>{wordsOf(entryNotPostedReasons, entry.reason)}</td>
                      <td>{entry.metAt}</td>
                      <td>{entry.times}</td>
                      <td>{formatDateTime(entry.firstAt)}</td>
                      <td>{formatDateTime(entry.lastAt)}</td>
                      {acts ? (
                        <td>
                          <button
                            type="button"
                            aria-label={`Close ${entry.entryKey}`}
                            onClick={() => {
                              close.reset()
                              setActing(entry)
                            }}
                          >
                            Close
                          </button>
                        </td>
                      ) : null}
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          ) : null
        }
      </Paged>
    </>
  )
}

function OpenItems() {
  const { params, setParams } = usePage()
  const chosen = params.get('account')
  const account = chosen !== null && chosen in openItemAccounts ? (chosen as OpenItemAccount) : 'BANK_TRANSFER_CLEARING'
  const items = useQuery({ queryKey: ['ledger', 'open-items', account], queryFn: () => findOpenItems(account) })
  const rows = items.data ?? []
  return (
    <>
      <p className="summary">
        The owners of a clearing or a suspense account whose lines do not add up to 0, oldest first, at most 200.
      </p>
      <div className="toolbar">
        <label className="grow">
          Account
          <select
            value={account}
            onChange={(event) => {
              setParams({ view: 'open-items', account: event.target.value })
            }}
          >
            {Object.entries(openItemAccounts).map(([code, label]) => (
              <option key={code} value={code}>
                {label}
              </option>
            ))}
          </select>
        </label>
      </div>
      {items.isPending ? <p className="muted">Loading...</p> : null}
      <ErrorNotice error={items.error} />
      {items.data && rows.length === 0 ? <p className="empty">No item of this account is open.</p> : null}
      <Paged rows={rows}>
        {(shown) =>
          shown.length > 0 ? (
            <div className="table-scroll">
              <table>
                <thead>
                  <tr>
                    <th>Owner</th>
                    <th>Amount</th>
                    <th>Opened</th>
                    <th>Open for</th>
                  </tr>
                </thead>
                <tbody>
                  {shown.map((item) => (
                    <tr key={`${item.accountOwner}-${item.currency}`}>
                      <td>{item.accountOwner}</td>
                      <td>{formatWon(item.amount)}</td>
                      <td>{formatDateTime(item.openedAt)}</td>
                      <td>{formatAge(item.ageSeconds)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          ) : null
        }
      </Paged>
    </>
  )
}

type Recount =
  | { kind: 'wallet'; membershipId: string }
  | { kind: 'account'; accountType: string; accountOwner: string; currency: string }

function subjectOf(recount: Recount) {
  return recount.kind === 'wallet' ? `wallet ${recount.membershipId}` : `account ${recount.accountOwner}`
}

function Clearing({ title, clearing }: { title: string; clearing: Reconciliation['directTopUpClearing'] }) {
  return (
    <div className="card">
      <h2>{title}</h2>
      <p className="amount">{formatWon(clearing.balance)}</p>
      <p className="muted">
        {clearing.items} open
        {clearing.oldestItemAgeSeconds === null ? '' : `, the oldest for ${formatAge(clearing.oldestItemAgeSeconds)}`}
      </p>
    </div>
  )
}

function ReconciliationView() {
  const { editMembers: acts } = useAccess()
  const queryClient = useQueryClient()
  const reconciliation = useQuery({ queryKey: ['ledger', 'reconciliation'], queryFn: findReconciliation })
  const [acting, setActing] = useState<Recount | null>(null)
  const wallet = useMutation({
    mutationFn: recountWalletReserved,
    onSuccess: () => {
      setActing(null)
      void queryClient.invalidateQueries({ queryKey: ['ledger'] })
    },
  })
  const account = useMutation({
    mutationFn: recountAccountBalance,
    onSuccess: () => {
      setActing(null)
      void queryClient.invalidateQueries({ queryKey: ['ledger'] })
    },
  })
  const start = (recount: Recount) => {
    wallet.reset()
    account.reset()
    setActing(recount)
  }
  const data = reconciliation.data
  return (
    <>
      <p className="summary">
        The ledger against the wallets. The difference is 0 when every change of a wallet went through the ledger.
        Counting a wallet or an account again sets what it reserves or books to what the ledger and its open holds say,
        and moves no money.
      </p>
      {reconciliation.isPending ? <p className="muted">Loading...</p> : null}
      <ErrorNotice error={reconciliation.error} />
      {wallet.data ? (
        <Done>
          Wallet {wallet.data.membershipId} reserves {formatWon(wallet.data.reservedAfter)}, was{' '}
          {formatWon(wallet.data.reservedBefore)}.
        </Done>
      ) : null}
      {account.data ? (
        <Done>
          Account {account.data.accountOwner} books {formatWon(account.data.bookedAfter)} and reserves{' '}
          {formatWon(account.data.reservedAfter)}.
        </Done>
      ) : null}
      {acting ? (
        <>
          <ErrorNotice error={acting.kind === 'wallet' ? wallet.error : account.error} />
          <EvidenceForm
            key={subjectOf(acting)}
            subject={subjectOf(acting)}
            action="Count again"
            busy={wallet.isPending || account.isPending}
            onSend={(evidence) => {
              if (acting.kind === 'wallet') wallet.mutate({ membershipId: acting.membershipId, ...evidence })
              else account.mutate({ ...acting, ...evidence })
            }}
            onCancel={() => {
              setActing(null)
            }}
          />
        </>
      ) : null}
      {data ? (
        <>
          <div className="grid">
            <div className="card">
              <h2>Difference</h2>
              <p className="amount">{formatWon(data.difference)}</p>
              <p className="muted">
                {data.difference === 0 && data.unbalancedEntries === 0 && data.mismatchedWalletCount === 0
                  ? 'The ledger and the wallets agree.'
                  : `${String(data.unbalancedEntries)} unbalanced entries, ${String(data.mismatchedWalletCount)} wallets that differ from the ledger.`}
              </p>
            </div>
            <Clearing title="Direct top-ups not yet seen at the bank" clearing={data.directTopUpClearing} />
            <Clearing title="Bank transfers on their way" clearing={data.bankTransferClearing} />
          </div>
          {data.mismatchedWallets.length > 0 ? (
            <section className="card member-history" aria-label="Wallets that differ from the ledger">
              <h2>Wallets that differ from the ledger ({data.mismatchedWalletCount})</h2>
              <div className="table-scroll">
                <table>
                  <thead>
                    <tr>
                      <th>Member</th>
                      <th>Wallet</th>
                      <th>Ledger</th>
                    </tr>
                  </thead>
                  <tbody>
                    {data.mismatchedWallets.map((row) => (
                      <tr key={row.membershipId}>
                        <td>{row.membershipId}</td>
                        <td>{formatWon(row.walletBalance)}</td>
                        <td>{formatWon(row.ledgerBalance)}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </section>
          ) : null}
          <section className="card member-history" aria-label="Reserved amounts that differ from the holds">
            <h2>Reserved amounts that differ from the holds ({data.mismatchedReservedCount})</h2>
            {data.mismatchedReserved.length === 0 ? (
              <p className="muted">Every wallet reserves what its open holds set aside.</p>
            ) : (
              <div className="table-scroll">
                <table>
                  <thead>
                    <tr>
                      <th>Member</th>
                      <th>Reserved</th>
                      <th>Open holds</th>
                      {acts ? <th>Action</th> : null}
                    </tr>
                  </thead>
                  <tbody>
                    {data.mismatchedReserved.map((row) => (
                      <tr key={row.membershipId}>
                        <td>{row.membershipId} </td>
                        <td>{formatWon(row.reserved)}</td>
                        <td>{formatWon(row.openHolds)}</td>
                        {acts ? (
                          <td>
                            <button
                              type="button"
                              aria-label={`Count wallet ${row.membershipId} again`}
                              onClick={() => {
                                start({ kind: 'wallet', membershipId: row.membershipId })
                              }}
                            >
                              Count again
                            </button>
                          </td>
                        ) : null}
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </section>
          <section className="card member-history" aria-label="Merchant balances that differ from their lines">
            <h2>Merchant balances that differ from their lines ({data.mismatchedAccountBalanceCount})</h2>
            {data.mismatchedAccountBalances.length === 0 ? (
              <p className="muted">Every merchant balance equals its lines and its open holds.</p>
            ) : (
              <div className="table-scroll">
                <table>
                  <thead>
                    <tr>
                      <th>Merchant</th>
                      <th>Booked</th>
                      <th>Ledger</th>
                      <th>Reserved</th>
                      <th>Open holds</th>
                      {acts ? <th>Action</th> : null}
                    </tr>
                  </thead>
                  <tbody>
                    {data.mismatchedAccountBalances.map((row) => (
                      <tr key={`${row.accountType}-${row.accountOwner}-${row.currency}`}>
                        <td>{row.accountOwner} </td>
                        <td>{formatWon(row.booked)}</td>
                        <td>{formatWon(row.ledgerBalance)}</td>
                        <td>{formatWon(row.reserved)}</td>
                        <td>{formatWon(row.openHolds)}</td>
                        {acts ? (
                          <td>
                            <button
                              type="button"
                              aria-label={`Count account ${row.accountOwner} again`}
                              onClick={() => {
                                start({
                                  kind: 'account',
                                  accountType: row.accountType,
                                  accountOwner: row.accountOwner,
                                  currency: row.currency,
                                })
                              }}
                            >
                              Count again
                            </button>
                          </td>
                        ) : null}
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </section>
        </>
      ) : null}
    </>
  )
}

export function Ledger() {
  const [params, setParams] = useSearchParams()
  const view = viewOf(params.get('view'))
  return (
    <>
      <h1>Ledger</h1>
      <nav className="tabs" aria-label="Ledger views">
        {Object.entries(views).map(([key, label]) => (
          <button
            key={key}
            type="button"
            aria-current={key === view ? 'page' : undefined}
            onClick={() => {
              setParams(key === 'holds' ? {} : { view: key })
            }}
          >
            {label}
          </button>
        ))}
      </nav>
      {view === 'holds' ? <Holds /> : null}
      {view === 'not-posted' ? <NotPosted /> : null}
      {view === 'open-items' ? <OpenItems /> : null}
      {view === 'reconciliation' ? <ReconciliationView /> : null}
    </>
  )
}
