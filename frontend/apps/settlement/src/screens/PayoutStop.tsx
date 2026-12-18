import { payoutStopCauses } from '@jaypay/ui/words'
import { ServerError } from '@jaypay/api/client'
import { CursorPager } from '@jaypay/ui/CursorPager'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime } from '@jaypay/ui/format'
import { useTrail } from '@jaypay/ui/trail'
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { createContext, useContext, useState } from 'react'
import {
  findMerchantPayoutStops,
  findPayoutStop,
  liftPayoutStop,
  reasonCodes,
  stopPayouts,
  type ControlBlock,
  type ControlSeen,
  type LiftPayoutStop,
  type PayoutStop as Stop,
  type StopPayouts,
} from '../api/payout'
import { exportPaths } from '../api/export'
import { EvidenceForm } from '../EvidenceForm'
import { ExportMenu } from '../ExportMenu'
import { useAccess, useMemberId } from '../permissions'

const stopOfBlock: Record<string, string> = {
  STAFF: 'STAFF',
  LEDGER: 'LEDGER_DOES_NOT_RECONCILE',
  EVIDENCE_GAP: 'EVIDENCE_GAP',
}

const blockOfStop: Record<string, string> = Object.fromEntries(
  Object.entries(stopOfBlock).map(([block, stop]) => [stop, block]),
)

const controlReadEveryMs = 15_000

const liftedByAReconciliation =
  'A settlement manager asks money-service to read the ledger again, and the block is lifted only when that read balances.'
const closedByTheNextReconciliation =
  'No staff member lifts this block. The next completed reconciliation of the ledger in money-service closes it.'

function labelOf(labels: Record<string, string>, code: string | null) {
  return code === null ? '-' : (labels[code] ?? code)
}

function useRefresh() {
  const queryClient = useQueryClient()
  return () => {
    void queryClient.invalidateQueries({ queryKey: ['payout-stop'] })
    void queryClient.invalidateQueries({ queryKey: ['payout-stop-merchants'] })
  }
}

const refusalsOfMoney: Record<string, string> = {
  STALE_EVIDENCE:
    'The payout control of money-service changed after this page read it, so nothing was lifted. The page has read it again: look at the block and send the lift again.',
  OTHER_INCARNATION:
    'The payout control of money-service is not the one this page read, so nothing was lifted. The page has read it again.',
  LEDGER_MISMATCH_FOUND: 'The ledger was read again and still does not balance, so the block stays open.',
  PAYOUT_BLOCK_NOT_OPEN: 'This block is not open any more. The page has read the open blocks again.',
}

const heldBy: Record<string, string> = {
  CONTROL_NOT_READ: 'Do not start: the payout control was not read',
  BLOCK: 'Do not start: a block of every merchant is open',
  RUN_PAST_ITS_DEADLINE:
    'Do not start: a scheduled reconciliation of the ledger is past its deadline, and money-service refuses every new payout entry until none is',
  EVIDENCE_TOO_OLD:
    'Do not start: the last completed read of the ledger is older than it may be, and money-service refuses every new payout entry until a reconciliation completes',
}

const CommandsAreKeyed = createContext(false)

function CommandError({ error, again }: { error: Error | null; again: (() => void) | null }) {
  if (error === null) return null
  if (again !== null && !(error instanceof ServerError)) return null
  const answered = error instanceof ServerError ? error.answered : null
  return (
    <>
      <ErrorNotice error={error} />
      {answered === null ? null : (
        <p className="notice notice-error" role="alert">
          {refusalsOfMoney[answered.error] ?? `money-service answered ${answered.error}: ${answered.message}`}
        </p>
      )}
    </>
  )
}

function unanswered(error: Error | null) {
  return error !== null && !(error instanceof ServerError && error.status < 500)
}

function useCommand<Command extends { commandKey: string }, Answer>(
  send: (command: Command) => Promise<Answer>,
  onSuccess?: () => void,
) {
  const refresh = useRefresh()
  const keyed = useContext(CommandsAreKeyed)
  const sent = useMutation({
    mutationFn: send,
    onSuccess: () => {
      onSuccess?.()
    },
    onSettled: refresh,
  })
  const last = sent.variables
  return {
    sent,
    start: (command: Omit<Command, 'commandKey'>) => {
      sent.mutate({ ...command, commandKey: crypto.randomUUID() } as Command)
    },
    again:
      keyed && unanswered(sent.error) && last !== undefined
        ? () => {
            sent.mutate(last)
          }
        : null,
  }
}

function SendAgain({ again, pending }: { again: (() => void) | null; pending: boolean }) {
  return again === null ? null : (
    <div className="stack">
      <p className="notice notice-info" role="status">
        No answer says whether the command was taken. Send the same command again: it is carried out once.
      </p>
      <button type="button" disabled={pending} onClick={again}>
        Send the same command again
      </button>
    </div>
  )
}

type Target = { merchantId?: string; blockId?: number; seen?: ControlSeen }

function Lift({ target, subject, label, done }: { target: Target; subject: string; label: string; done: string }) {
  const lift = useCommand<LiftPayoutStop, { stopped: boolean }>(liftPayoutStop)
  return (
    <div className="stack">
      <EvidenceForm
        subject={subject}
        buttons={[{ key: 'lift', label }]}
        pending={lift.sent.isPending}
        onAct={(_, evidence) => {
          lift.start({ ...evidence, ...target })
        }}
      />
      {lift.sent.data ? (
        <p className="notice notice-success" role="status">
          {done}
        </p>
      ) : null}
      <CommandError error={lift.sent.error} again={lift.again} />
      <SendAgain again={lift.again} pending={lift.sent.isPending} />
    </div>
  )
}

function StopEveryPayout() {
  const stop = useCommand<StopPayouts, { stopped: boolean }>(stopPayouts)
  return (
    <section className="stack">
      <h2>Stop every payout</h2>
      <EvidenceForm
        subject="stopping every payout"
        buttons={[{ key: 'stop', label: 'Stop every payout' }]}
        pending={stop.sent.isPending}
        onAct={(_, evidence) => {
          stop.start(evidence)
        }}
      />
      {stop.sent.data ? (
        <p className="notice notice-success" role="status">
          No new payout starts for any merchant.
        </p>
      ) : null}
      <CommandError error={stop.sent.error} again={stop.again} />
      <SendAgain again={stop.again} pending={stop.sent.isPending} />
    </section>
  )
}

function StopOneMerchant() {
  const [merchantId, setMerchantId] = useState('')
  const stop = useCommand<StopPayouts, { merchantId?: string | null }>(stopPayouts, () => {
    setMerchantId('')
  })
  return (
    <section className="stack">
      <h2>Stop the payouts of one merchant</h2>
      <label>
        Merchant id
        <input
          value={merchantId}
          maxLength={20}
          onChange={(event) => {
            setMerchantId(event.target.value)
          }}
        />
      </label>
      <EvidenceForm
        subject="stopping the payouts of a merchant"
        buttons={[{ key: 'stop', label: 'Stop the payouts of this merchant' }]}
        pending={stop.sent.isPending || merchantId.trim() === ''}
        onAct={(_, evidence) => {
          stop.start({ ...evidence, merchantId: merchantId.trim() })
        }}
      />
      {stop.sent.data ? (
        <p className="notice notice-success" role="status">
          The payouts of merchant {stop.sent.data.merchantId} are stopped.
        </p>
      ) : null}
      <CommandError error={stop.sent.error} again={stop.again} />
      <SendAgain again={stop.again} pending={stop.sent.isPending} />
    </section>
  )
}

function ActionOnBlock({
  cause,
  blockId,
  merchantId,
  seen,
}: {
  cause: string
  blockId: number
  merchantId: string | null
  seen: ControlSeen | null
}) {
  const of = merchantId === null ? 'every merchant' : `merchant ${merchantId}`
  const target = { blockId, ...(merchantId === null ? {} : { merchantId }) }
  if (cause === 'STAFF') {
    return seen === null ? (
      <p>The payout control was not read, so this block cannot be lifted yet.</p>
    ) : (
      <Lift
        target={{ ...target, seen }}
        subject={`lifting block ${String(blockId)} of ${of}`}
        label={`Lift block ${String(blockId)} of ${of}`}
        done={`Block ${String(blockId)} is lifted. Another block of ${of} may still be open.`}
      />
    )
  }
  if (cause === 'LEDGER') {
    return (
      <div className="stack">
        <p>{liftedByAReconciliation}</p>
        <Lift
          target={target}
          subject={`lifting block ${String(blockId)} of ${of} by a reconciliation`}
          label={`Lift block ${String(blockId)} of ${of} by a reconciliation`}
          done={`The ledger balanced, so block ${String(blockId)} is lifted. Another block of ${of} may still be open.`}
        />
      </div>
    )
  }
  return <p>{closedByTheNextReconciliation}</p>
}

function BlocksOfEveryMerchant({ blocks, seen }: { blocks: ControlBlock[]; seen: ControlSeen | null }) {
  const { acts } = useAccess()
  return (
    <section className="stack">
      <h2>Open blocks of every merchant</h2>
      {blocks.length === 0 ? <p className="empty">No block of every merchant is open.</p> : null}
      {blocks.length > 0 ? (
        <table aria-label="Open blocks of every merchant">
          <thead>
            <tr>
              <th>Block</th>
              <th>Cause</th>
              <th>Opened at</th>
              <th>Opened by</th>
              <th>Reason code</th>
              <th>Why</th>
              <th>Reference</th>
              {acts ? <th>Lift</th> : null}
            </tr>
          </thead>
          <tbody>
            {blocks.map((block) => (
              <tr key={block.blockId}>
                <td>{block.blockId}</td>
                <td>{labelOf(payoutStopCauses, stopOfBlock[block.cause] ?? 'UNKNOWN')}</td>
                <td>{formatDateTime(block.openedAt)}</td>
                <td>{block.staff ?? '-'}</td>
                <td>{labelOf(reasonCodes, block.reasonCode)}</td>
                <td>{block.reason ?? '-'}</td>
                <td>{block.reference ?? '-'}</td>
                {acts ? (
                  <td>
                    <ActionOnBlock cause={block.cause} blockId={block.blockId} merchantId={null} seen={seen} />
                  </td>
                ) : null}
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
    </section>
  )
}

function MerchantStops({ commands, seen }: { commands: boolean; seen: ControlSeen | null }) {
  const { acts } = useAccess()
  const memberId = useMemberId()
  const trail = useTrail()
  const stops = useQuery({
    queryKey: ['payout-stop-merchants', trail.before],
    queryFn: () => findMerchantPayoutStops(trail.before),
    placeholderData: keepPreviousData,
  })
  const rows = (stops.data?.stops ?? []).filter((stop): stop is Stop & { merchantId: string } => stop.merchantId !== null)
  const lifts = acts && commands
  return (
    <section className="stack">
      <h2>Merchants whose payouts are stopped</h2>
      <ExportMenu what="the stopped merchants" path={exportPaths.merchantPayoutStops} />
      <ErrorNotice error={stops.error} />
      {stops.data?.stops.length === 0 ? (
        <p className="empty">
          {trail.before === null
            ? 'No merchant has its payouts stopped.'
            : 'No merchant on this page has its payouts stopped any more. Newer pages may still hold some.'}
        </p>
      ) : null}
      {rows.length > 0 ? (
        <table aria-label="Merchants whose payouts are stopped">
          <thead>
            <tr>
              <th>Merchant</th>
              <th>Cause</th>
              <th>Stopped at</th>
              <th>Stopped by</th>
              <th>Reason code</th>
              <th>Why</th>
              <th>Reference</th>
              {lifts ? <th>Lift</th> : null}
            </tr>
          </thead>
          <tbody>
            {rows.map((stop) => (
              <tr key={stop.blockId ?? stop.stopId ?? stop.merchantId}>
                <td>{memberId(stop.merchantId)}</td>
                <td>{labelOf(payoutStopCauses, stop.cause)}</td>
                <td>{stop.stoppedAt === null ? '-' : formatDateTime(stop.stoppedAt)}</td>
                <td>{stop.stoppedBy ?? '-'}</td>
                <td>{labelOf(reasonCodes, stop.reasonCode)}</td>
                <td>{stop.reason ?? '-'}</td>
                <td>{stop.reference ?? '-'}</td>
                {lifts ? (
                  <td>
                    {typeof stop.blockId === 'number' ? (
                      <ActionOnBlock
                        cause={blockOfStop[stop.cause ?? ''] ?? 'UNKNOWN'}
                        blockId={stop.blockId}
                        merchantId={stop.merchantId}
                        seen={seen}
                      />
                    ) : (
                      <Lift
                        target={{ merchantId: stop.merchantId }}
                        subject={`lifting the stop of merchant ${stop.merchantId}`}
                        label={`Lift the stop of merchant ${stop.merchantId}`}
                        done={`The payouts of merchant ${stop.merchantId} run again.`}
                      />
                    )}
                  </td>
                ) : null}
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      <CursorPager trail={trail} nextBefore={stops.data?.nextBefore} busy={stops.isFetching} />
    </section>
  )
}

function LatestStop({ stop }: { stop: Stop }) {
  return (
    <dl>
      <dt>Payouts</dt>
      <dd>{stop.stopped ? 'Stopped' : 'Running'}</dd>
      <dt>Cause</dt>
      <dd>{labelOf(payoutStopCauses, stop.cause)}</dd>
      <dt>Stopped at</dt>
      <dd>{stop.stoppedAt === null ? '-' : formatDateTime(stop.stoppedAt)}</dd>
      <dt>Stopped by</dt>
      <dd>{stop.stoppedBy ?? '-'}</dd>
      <dt>Reason code</dt>
      <dd>{labelOf(reasonCodes, stop.reasonCode)}</dd>
      <dt>Why</dt>
      <dd>{stop.reason ?? '-'}</dd>
      <dt>Reference</dt>
      <dd>{stop.reference ?? '-'}</dd>
      <dt>Lifted at</dt>
      <dd>{stop.liftedAt === null ? '-' : formatDateTime(stop.liftedAt)}</dd>
      <dt>Lifted by</dt>
      <dd>{stop.liftedBy ?? '-'}</dd>
      <dt>Reason for the lift</dt>
      <dd>{stop.liftReason ?? '-'}</dd>
      <dt>Reason code of the lift</dt>
      <dd>{labelOf(reasonCodes, stop.liftReasonCode)}</dd>
      <dt>Reference of the lift</dt>
      <dd>{stop.liftReference ?? '-'}</dd>
    </dl>
  )
}

function UnderThisService({ stop }: { stop: Stop }) {
  const { acts } = useAccess()
  return (
    <>
      <LatestStop stop={stop} />
      {stop.stopped && acts ? (
        <Lift target={{}} subject="lifting the stop" label="Lift the stop" done="Payouts run again." />
      ) : null}
      {!stop.stopped && acts ? <StopEveryPayout /> : null}
      <MerchantStops commands seen={null} />
      {acts ? <StopOneMerchant /> : null}
    </>
  )
}

function InHandover({ stop }: { stop: Stop }) {
  return (
    <>
      <p className="notice notice-info" role="status">
        The authority over the stops of the payouts is being handed over to money-service. No new payout starts, and no
        stop is stored or lifted until a settlement admin ends the handover. A payout the bank already took may still
        be paid.
      </p>
      <h2>The latest stop before the handover</h2>
      <LatestStop stop={stop} />
      <MerchantStops commands={false} seen={null} />
    </>
  )
}

function UnderMoney({ stop }: { stop: Stop }) {
  const { acts } = useAccess()
  const control = stop.control
  const read = control?.read === true
  const seen =
    control !== undefined && control.incarnation !== null && control.revision !== null
      ? { incarnation: control.incarnation, revision: control.revision }
      : null
  const ofEvery = (control?.blocks ?? []).filter((block) => block.merchantId === null)
  const stoppedByAPerson = ofEvery.some((block) => block.cause === 'STAFF')
  return (
    <CommandsAreKeyed.Provider value>
      {read ? null : (
        <p className="notice notice-error" role="alert">
          The payout control of money-service could not be read, so no new payout starts and the open blocks are not
          known. This page reads it again every 15 seconds.
        </p>
      )}
      <dl>
        <dt>Authority</dt>
        <dd>money-service</dd>
        <dt>New payouts</dt>
        <dd>
          {stop.newPayoutsStart === true
            ? 'Start for every merchant without a block of its own'
            : (heldBy[stop.newPayoutsHeldBy ?? ''] ?? 'Do not start')}
        </dd>
        <dt>Ledger read at</dt>
        <dd>{control?.evidenceReadAt ? formatDateTime(control.evidenceReadAt) : '-'}</dd>
        <dt>Oldest ledger read that still counts</dt>
        <dd>
          {control?.evidenceMaxAgeSeconds === null || control?.evidenceMaxAgeSeconds === undefined
            ? '-'
            : `${String(control.evidenceMaxAgeSeconds)} seconds`}
        </dd>
        <dt>Revision of the control</dt>
        <dd>{control?.revision ?? '-'}</dd>
      </dl>
      {read ? <BlocksOfEveryMerchant blocks={ofEvery} seen={seen} /> : null}
      {acts && !stoppedByAPerson ? <StopEveryPayout /> : null}
      <MerchantStops commands={read} seen={seen} />
      {acts ? <StopOneMerchant /> : null}
    </CommandsAreKeyed.Provider>
  )
}

export function PayoutStop() {
  const stop = useQuery({
    queryKey: ['payout-stop'],
    queryFn: findPayoutStop,
    refetchInterval: (query) => (query.state.data?.authority === 'MONEY' ? controlReadEveryMs : false),
  })
  const authority = stop.data?.authority ?? 'LEGACY'
  return (
    <>
      <h1>Payout stop</h1>
      <p className="summary">
        A stop keeps new payouts from starting, for every merchant or for one. It does not take back a payout the bank
        already took. A settlement manager stops and lifts with a reason code, a reason and a reference, and a ledger
        that does not reconcile stops by itself. Each stop is recorded with when, why and by whom.
      </p>
      <ErrorNotice error={stop.error} />
      {stop.data && authority === 'LEGACY' ? <UnderThisService stop={stop.data} /> : null}
      {stop.data && authority === 'CUTOVER' ? <InHandover stop={stop.data} /> : null}
      {stop.data && authority === 'MONEY' ? <UnderMoney stop={stop.data} /> : null}
      {stop.data && !['LEGACY', 'CUTOVER', 'MONEY'].includes(authority) ? (
        <p className="notice notice-error" role="alert">
          This page does not know the authority {authority} over the stops of the payouts, so it shows no state and
          offers no action.
        </p>
      ) : null}
    </>
  )
}
