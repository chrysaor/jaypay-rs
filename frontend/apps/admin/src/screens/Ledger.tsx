import { ServerError } from '@jaypay/api/client'
import { useEvidence } from '@jaypay/ui/evidence'
import { EvidenceFields } from '@jaypay/ui/EvidenceFields'
import { StatusBadge } from '@jaypay/ui/StatusBadge'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { Sending } from '@jaypay/ui/Sending'
import { readForm } from '@jaypay/ui/form'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { entryNotPostedReasons, wordsOf } from '@jaypay/ui/words'
import { QueuePager } from '@jaypay/ui/QueuePager'
import { useQueueMark } from '@jaypay/ui/queueMark'
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState, type ReactNode } from 'react'
import { useSearchParams } from 'react-router'
import {
  closeEntryNotPosted,
  findEntriesNotPosted,
  findOpenHolds,
  findOpenItems,
  findReconciliation,
  ledgerAccounts,
  holdAccountTypes,
  openItemAccounts,
  recountAccountBalance,
  recountWalletReserved,
  recordAdjustment,
  releaseHold,
  type EntryNotPosted,
  type Evidence,
  type HoldAccountType,
  type LedgerAccount,
  type OpenHold,
  type OpenItemAccount,
  type Reconciliation,
} from '../api/ledger'
import { isApproval, waitingFor } from '../api/approval'
import { reasonCodes, type ReasonCode } from '../api/remittanceReview'
import { useAccess } from '../permissions'
import { Paged } from './Paged'
import { usePage } from './usePage'

const views = {
  holds: 'Open holds',
  'not-posted': 'Entries not posted',
  'open-items': 'Open items',
  reconciliation: 'Reconciliation',
  adjustment: 'Adjustment',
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
  const evidence = useEvidence<ReasonCode>('SYSTEM_FAULT')
  return (
    <form
      className="card stack"
      onSubmit={(event) => {
        event.preventDefault()
        onSend({ ...evidence.taken() })
      }}
    >
      <EvidenceFields subject={subject} codes={reasonCodes} evidence={evidence} referenceLabel="Evidence" />
      <div className="toolbar">
        <button className="primary" disabled={busy || !evidence.given}>
          {action}
        </button>
        <button type="button" onClick={onCancel}>
          Cancel
        </button>
      </div>
      <Sending pending={busy} />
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
                          <StatusBadge tone="warn">Past its time</StatusBadge>
                        ) : (
                          <StatusBadge tone="off">Open</StatusBadge>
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
  const mark = useQueueMark('openItemsAfter')
  const items = useQuery({
    queryKey: ['ledger', 'open-items', account, mark.after],
    queryFn: () => findOpenItems(account, mark.after),
    placeholderData: keepPreviousData,
  })
  const rows = items.data?.openItems ?? []
  const total = items.data?.total ?? 0
  return (
    <>
      <p className="summary">
        The owners of a clearing or a suspense account whose lines do not add up to 0, oldest first, 50 to a page.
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
      {total > 0 ? (
        <p>
          {String(total)} open item{total === 1 ? '' : 's'}, the oldest first.
        </p>
      ) : null}
      {items.data && rows.length === 0 ? <p className="empty">No item of this account is open.</p> : null}
      {rows.length > 0 ? (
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
              {rows.map((item) => (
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
      ) : null}
      <QueuePager mark={mark} nextAfter={items.data?.nextAfter} busy={items.isFetching} label="Pages of the open items" />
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

type DraftLine = { key: number; accountType: LedgerAccount; accountOwner: string; amount: string }

const fewestLines = 2
const mostLines = 20

function wholeOf(amount: string) {
  const trimmed = amount.trim()
  if (!/^-?[0-9]+$/.test(trimmed)) return null
  const whole = Number(trimmed)
  return Number.isSafeInteger(whole) && whole !== 0 ? whole : null
}

function ownedBy(accountType: LedgerAccount) {
  return ledgerAccounts[accountType].owner
}

const firstLines: DraftLine[] = [
  { key: 1, accountType: 'MERCHANT_PAYABLES', accountOwner: '', amount: '' },
  { key: 2, accountType: 'ADJUSTMENTS', accountOwner: '', amount: '' },
]

const requestIdSpentBy = [
  'ADJUSTMENT_REQUEST_ENDED',
  'REQUEST_ID_USED_FOR_ANOTHER_ADJUSTMENT',
  'ADJUSTMENT_REQUEST_INCONSISTENT',
]

type AdjustmentAsked = Parameters<typeof recordAdjustment>[0]

const unansweredAdjustment = 'jaypay.admin.adjustment.unanswered'

function unansweredOf(): AdjustmentAsked | null {
  const kept = sessionStorage.getItem(unansweredAdjustment)
  return kept === null ? null : (JSON.parse(kept) as AdjustmentAsked)
}

function keptUnanswered(asked: AdjustmentAsked | null) {
  if (asked === null) sessionStorage.removeItem(unansweredAdjustment)
  else sessionStorage.setItem(unansweredAdjustment, JSON.stringify(asked))
}

type Refused = 'spent' | 'nothing recorded' | 'not taken yet' | 'unknown'

function refusedAs(error: unknown, uncertain: boolean): Refused {
  if (error instanceof ServerError && error.code !== null && requestIdSpentBy.includes(error.code)) return 'spent'
  if (uncertain || !(error instanceof ServerError)) return 'unknown'
  if (error.status === 404 && error.code === null) return 'not taken yet'
  return error.code !== null || error.status < 500 ? 'nothing recorded' : 'unknown'
}

function draftsOf(asked: AdjustmentAsked): DraftLine[] {
  return asked.lines.map((line, index) => ({ key: index + 1, ...line, amount: String(line.amount) }))
}

function AdjustmentForm() {
  const queryClient = useQueryClient()
  const [restored] = useState(unansweredOf)
  const evidence = useEvidence<ReasonCode>('SYSTEM_FAULT', restored ?? undefined)
  const [incident, setIncident] = useState(restored?.incident ?? '')
  const [next, setNext] = useState((restored?.lines.length ?? fewestLines) + 1)
  const [lines, setLines] = useState<DraftLine[]>(restored ? draftsOf(restored) : firstLines)
  const [requestId, setRequestId] = useState(() => restored?.requestId ?? crypto.randomUUID())
  const [sentBody, setSentBody] = useState<AdjustmentAsked | null>(restored)
  const [uncertain, setUncertain] = useState(restored !== null)
  const [refused, setRefused] = useState<Refused | null>(null)
  const record = useMutation({
    mutationFn: recordAdjustment,
    onSuccess: () => {
      keptUnanswered(null)
      setRefused(null)
      setUncertain(false)
      evidence.clear()
      void queryClient.invalidateQueries({ queryKey: ['ledger'] })
    },
    onError: (error, asked) => {
      const answer = refusedAs(error, uncertain)
      setRefused(answer)
      if (answer === 'unknown') {
        setUncertain(true)
        keptUnanswered(asked)
      } else {
        keptUnanswered(null)
      }
      if (answer === 'nothing recorded' || answer === 'not taken yet') setSentBody(null)
    },
  })
  const send = (asked: AdjustmentAsked) => {
    setSentBody(asked)
    setRefused(null)
    record.mutate(asked)
  }
  const change = (key: number, changed: Partial<DraftLine>) => {
    setLines((current) => current.map((line) => (line.key === key ? { ...line, ...changed } : line)))
  }
  const amounts = lines.map((line) => wholeOf(line.amount))
  const sum = amounts.reduce<bigint>((total, amount) => total + BigInt(amount ?? 0), 0n)
  const linesReady = lines.every(
    (line, index) => amounts[index] !== null && (ownedBy(line.accountType) === null || line.accountOwner.trim() !== ''),
  )
  const unreadable = lines.flatMap((line, index) =>
    line.amount.trim() !== '' && amounts[index] === null ? [index + 1] : [],
  )
  const recorded = record.data !== undefined
  const spent = refused === 'spent'
  const locked = sentBody !== null
  const ready = !locked && incident.trim() !== '' && linesReady && sum === 0n && evidence.given && evidence.referenced
  const startAgain = () => {
    record.reset()
    evidence.clear()
    keptUnanswered(null)
    setIncident('')
    setLines(firstLines)
    setRequestId(crypto.randomUUID())
    setSentBody(null)
    setUncertain(false)
    setRefused(null)
  }
  return (
    <form
      className="card stack"
      onSubmit={(event) => {
        event.preventDefault()
        send({
          requestId,
          incident: incident.trim(),
          lines: lines.map((line, index) => ({
            accountType: line.accountType,
            accountOwner: ownedBy(line.accountType) === null ? '' : line.accountOwner.trim(),
            amount: amounts[index] ?? 0,
          })),
          ...evidence.taken(),
        })
      }}
    >
      <fieldset className="stack" disabled={locked}>
        <label>
          Incident
          <input
            value={incident}
            maxLength={200}
            onChange={(event) => {
              setIncident(event.target.value)
            }}
          />
        </label>
        <table>
          <thead>
            <tr>
              <th>Line</th>
              <th>Account</th>
              <th>Owner</th>
              <th>Amount, a debit positive</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {lines.map((line, index) => {
              const number = String(index + 1)
              const owner = ownedBy(line.accountType)
              return (
                <tr key={line.key}>
                  <td>{number}</td>
                  <td>
                    <select
                      aria-label={`Account of line ${number}`}
                      value={line.accountType}
                      onChange={(event) => {
                        change(line.key, { accountType: event.target.value as LedgerAccount })
                      }}
                    >
                      {Object.entries(ledgerAccounts).map(([code, account]) => (
                        <option key={code} value={code}>
                          {account.label}
                        </option>
                      ))}
                    </select>
                  </td>
                  <td>
                    <input
                      aria-label={`Owner of line ${number}`}
                      placeholder={owner ?? 'No owner'}
                      disabled={owner === null}
                      value={owner === null ? '' : line.accountOwner}
                      maxLength={200}
                      onChange={(event) => {
                        change(line.key, { accountOwner: event.target.value })
                      }}
                    />
                  </td>
                  <td>
                    <input
                      aria-label={`Amount of line ${number}`}
                      inputMode="numeric"
                      value={line.amount}
                      onChange={(event) => {
                        change(line.key, { amount: event.target.value })
                      }}
                    />
                  </td>
                  <td>
                    {lines.length > fewestLines ? (
                      <button
                        type="button"
                        onClick={() => {
                          setLines((current) => current.filter((kept) => kept.key !== line.key))
                        }}
                      >
                        Remove line {number}
                      </button>
                    ) : null}
                  </td>
                </tr>
              )
            })}
          </tbody>
        </table>
        <div className="toolbar">
          <button
            type="button"
            disabled={lines.length >= mostLines}
            onClick={() => {
              setLines((current) => [...current, { key: next, accountType: 'ADJUSTMENTS', accountOwner: '', amount: '' }])
              setNext(next + 1)
            }}
          >
            Add a line
          </button>
        </div>
        {unreadable.map((number) => (
          <p key={number} className="summary">
            Line {String(number)} needs a whole amount other than 0, at most {Number.MAX_SAFE_INTEGER.toLocaleString('en-US')} either
            way.
          </p>
        ))}
        {sum === 0n ? null : <p className="summary">The lines add up to {formatWon(Number(sum))} and must add up to 0.</p>}
        <EvidenceFields subject="the adjustment" codes={reasonCodes} evidence={evidence} referenceLabel="Evidence" />
      </fieldset>
      <div className="toolbar">
        <button className="primary" disabled={record.isPending || !ready}>
          Record the adjustment
        </button>
      </div>
      <Sending pending={record.isPending} />
      {record.data ? (
        <Done>
          {isApproval(record.data)
            ? waitingFor(record.data)
            : `Adjustment ${String(record.data.adjustmentId)} is recorded as the entry ${record.data.entryKey}.`}
        </Done>
      ) : null}
      {uncertain && !recorded && !spent && sentBody ? (
        <>
          <p className="notice notice-error" role="alert">
            It is not known whether the adjustment of {sentBody.incident} was recorded. Send it again: the same request is
            recorded once, and its answer says what was recorded.
          </p>
          <div className="toolbar">
            <button
              type="button"
              className="primary"
              disabled={record.isPending}
              onClick={() => {
                send(sentBody)
              }}
            >
              Send again
            </button>
          </div>
        </>
      ) : refused === 'not taken yet' ? (
        <p className="notice notice-error" role="alert">
          The service is being updated and does not take adjustments yet, so nothing was recorded. Send it again in a few
          minutes.
        </p>
      ) : (
        <ErrorNotice error={record.error} />
      )}
      {spent ? (
        <p className="summary">
          This request is not sent again. Look for the adjustment under Approvals and in the ledger before you start a new
          one.
        </p>
      ) : null}
      {recorded || spent ? (
        <div className="toolbar">
          <button type="button" onClick={startAgain}>
            Start a new adjustment
          </button>
        </div>
      ) : null}
    </form>
  )
}

function AdjustmentView() {
  const { editMembers: acts } = useAccess()
  return (
    <section>
      <h2>Adjustment</h2>
      <p className="summary">
        An adjustment corrects the ledger with an entry of its own: lines that add up to 0, a debit positive, under an
        incident, with the reason and the evidence. Above the limit a second person approves it before it is recorded,
        and one that would take what an open hold sets aside of what a merchant is owed is refused.
      </p>
      {acts ? <AdjustmentForm /> : <p className="empty">Only an operator or an admin records an adjustment.</p>}
    </section>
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
      {view === 'adjustment' ? <AdjustmentView /> : null}
    </>
  )
}
