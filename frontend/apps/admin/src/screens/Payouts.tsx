import { ErrorNotice } from "@jaypay/ui/ErrorNotice";
import { formatDateTime, formatWon } from "@jaypay/ui/format";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { Link, useSearchParams } from "react-router";
import {
  actOnPayout,
  changeReconcileSchedule,
  findPayouts,
  findReconcileSchedule,
  findReconcileScheduleChanges,
  findUnpaidPayments,
  payoutStatuses,
  reconcileEveryLimits,
  settleAgain,
  type Evidence,
  type Payout,
  type PayoutAction,
  type PayoutStatus,
  type UnpaidPayment,
} from "../api/payout";
import { reasonCodes, type ReasonCode } from "../api/remittanceReview";
import { Pager, PastLastPage } from "../Pager";
import { pageCount, pageOf, rowsOfPage } from "../pages";
import { isApproval, waitingFor } from "../api/approval";
import { useAccess } from "../permissions";

const reasons: Record<string, string> = {
  MERCHANT_SWITCHED_OFF: "The merchant is switched off",
  NO_BANK_ACCOUNT: "The merchant has no registered bank account",
  BANK_ACCOUNT_NOT_VALID: "The bank account of the merchant is not valid",
  LEDGER_REFUSED: "The ledger refused to record the payout",
  PAYMENT_DEBIT_NOT_IN_LEDGER: "The ledger holds no debit of the payment",
  PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT:
    "The ledger holds the debit of the payment for another merchant",
  PAYMENT_DEBIT_OF_ANOTHER_AMOUNT:
    "The ledger holds the debit of the payment with another amount",
  PAYMENT_DEBIT_OF_ANOTHER_FEE:
    "The ledger holds the debit of the payment with another fee",
  PAYOUT_UNCONFIRMED: "The bank has not answered the payout",
  PAYOUT_PROCESSING: "The bank still processes the payout",
  PAYOUT_NEEDS_REVIEW:
    "Nobody could ask the bank about the payout for too long",
  PAYOUT_NOT_SENT:
    "The bank never received the payout, and the next run sends a new attempt",
  PAYOUT_REFUSED: "The bank refused the payout",
  PAYOUT_CLOSED_BUT_PAID:
    "The bank paid a payout a person had closed as not paid without the bank",
  PAYOUT_NOT_SETTLED: "The bank paid, and the ledger has not confirmed it",
  NOT_TRIED: "No settlement run has tried it",
  MERCHANT_NOT_RECONCILED:
    "The payments of the merchant do not reconcile with the ledger",
};

const ledgerReasons = new Set([
  "LEDGER_REFUSED",
  "PAYMENT_DEBIT_NOT_IN_LEDGER",
  "PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT",
  "PAYMENT_DEBIT_OF_ANOTHER_AMOUNT",
  "PAYMENT_DEBIT_OF_ANOTHER_FEE",
]);

const statusLabels: Record<PayoutStatus, string> = {
  CLOSED_BUT_PAID: "Paid by the bank after a close as not paid",
  UNCONFIRMED: "Unconfirmed",
  PROCESSING: "Processing",
  NEEDS_REVIEW: "Needs review",
  REFUSED: "Refused",
  PAID_DESPITE_REFUSAL: "Paid despite a refusal",
  NOT_SENT: "Not sent",
  PAID: "Paid",
  CLOSED_AS_PAID: "Closed as paid",
  CLOSED_AS_NOT_PAID: "Closed as not paid",
};

const answers: Record<string, string> = {
  PAID: "The bank paid the payout.",
  REFUSED: "The bank refused the payout.",
  UNCONFIRMED: "The bank still has not answered.",
  PROCESSING: "The bank still processes the payout.",
  NEEDS_REVIEW: "The bank still has not answered, so the payout needs review.",
  NOT_SENT:
    "The bank never received the payout, so the next run sends a new attempt.",
  PAID_DESPITE_REFUSAL: "The bank refused the payout, and its money moved.",
  CLOSED_AS_PAID: "The payout is closed as paid.",
  CLOSED_AS_NOT_PAID:
    "The payout is closed as not paid, so the next run sends a new attempt.",
  CLOSED_BUT_PAID: "The bank paid the payout after it was closed as not paid.",
};

const outcomes: Record<string, string> = {
  BANK_VOIDED: "The bank voided it",
  BANK_SAID_NOT_PAID: "The bank said it was not paid",
  CLOSED_WITHOUT_THE_BANK: "Closed without the bank",
};

const actionLabels: Record<PayoutAction, string> = {
  "ask-again": "Ask the bank again",
  "new-attempt": "Send a new attempt",
  acknowledge: "Acknowledge",
  "acknowledge-closed-but-paid": "Acknowledge the late payment",
  "close-as-paid": "Close as paid",
  "close-as-not-paid": "Close as not paid",
};

function formatWaiting(seconds: number) {
  const minutes = Math.floor(seconds / 60);
  if (minutes < 1) return "under a minute";
  const hours = Math.floor(minutes / 60);
  if (hours < 1) return `${String(minutes)} min`;
  const days = Math.floor(hours / 24);
  return days < 1
    ? `${String(hours)} h ${String(minutes % 60)} min`
    : `${String(days)} d ${String(hours % 24)} h`;
}

const reasonCodeLabels: Partial<Record<string, string>> = reasonCodes;

function formatEvery(seconds: number) {
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.floor((seconds % 3600) / 60);
  const rest = seconds % 60;
  return [
    hours ? `${String(hours)} h` : "",
    minutes ? `${String(minutes)} min` : "",
    rest ? `${String(rest)} s` : "",
  ]
    .filter(Boolean)
    .join(" ");
}

function ChangeSchedule({ everySeconds }: { everySeconds: number }) {
  const queryClient = useQueryClient();
  const [seconds, setSeconds] = useState(String(everySeconds));
  const [reasonCode, setReasonCode] = useState<ReasonCode>("OTHER");
  const [reason, setReason] = useState("");
  const [reference, setReference] = useState("");
  const change = useMutation({
    mutationFn: changeReconcileSchedule,
    onSuccess: () => {
      setReason("");
      setReference("");
      void queryClient.invalidateQueries({ queryKey: ["reconcile-schedule"] });
    },
  });
  const wanted = Number(seconds);
  const inRange =
    Number.isInteger(wanted) &&
    wanted >= reconcileEveryLimits.shortest &&
    wanted <= reconcileEveryLimits.longest;
  return (
    <div className="stack">
      <label>
        Seconds between reconciliations
        <input
          type="number"
          min={reconcileEveryLimits.shortest}
          max={reconcileEveryLimits.longest}
          step={1}
          value={seconds}
          onChange={(event) => {
            setSeconds(event.target.value);
          }}
        />
      </label>
      <label>
        Reason code for the schedule
        <select
          value={reasonCode}
          onChange={(event) => {
            setReasonCode(event.target.value as ReasonCode);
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
        Reason for the schedule
        <input
          value={reason}
          maxLength={1000}
          onChange={(event) => {
            setReason(event.target.value);
          }}
        />
      </label>
      <label>
        Reference for the schedule
        <input
          value={reference}
          maxLength={200}
          onChange={(event) => {
            setReference(event.target.value);
          }}
        />
      </label>
      <div className="toolbar">
        <button
          type="button"
          disabled={
            change.isPending ||
            !inRange ||
            wanted === everySeconds ||
            reason.trim() === ""
          }
          onClick={() => {
            change.mutate({
              everySeconds: wanted,
              reasonCode,
              reason: reason.trim(),
              reference: reference.trim(),
            });
          }}
        >
          Change the schedule
        </button>
      </div>
      {change.data ? (
        <p className="notice notice-success" role="status">
          The payments of each merchant are now reconciled every{" "}
          {formatEvery(change.data.everySeconds)}.
        </p>
      ) : null}
      <ErrorNotice error={change.error} />
    </div>
  );
}

function ReconcileSchedule() {
  const { editMembers } = useAccess();
  const schedule = useQuery({
    queryKey: ["reconcile-schedule"],
    queryFn: findReconcileSchedule,
  });
  const changes = useQuery({
    queryKey: ["reconcile-schedule", "changes"],
    queryFn: findReconcileScheduleChanges,
  });
  return (
    <section aria-labelledby="reconcile-schedule">
      <h2 id="reconcile-schedule">Reconciliation of each merchant</h2>
      <p className="summary">
        payment-service checks the payments of each merchant against the ledger
        and the payouts on this schedule, and in every settlement run before it
        pays out. A mismatch holds the payouts of its merchant from the
        reconciliation that finds it. Every instance follows the stored schedule
        from its next check, and every change is recorded with its reason code,
        reason and reference.
      </p>
      <ErrorNotice error={schedule.error} />
      {schedule.data ? (
        <dl>
          <dt>Every</dt>
          <dd>{formatEvery(schedule.data.everySeconds)}</dd>
          <dt>Last reconciled</dt>
          <dd>{formatDateTime(schedule.data.checkedAt)}</dd>
          <dt>Next by</dt>
          <dd>
            {schedule.data.dueAt === null
              ? "The next check"
              : formatDateTime(schedule.data.dueAt)}
          </dd>
        </dl>
      ) : null}
      {schedule.data && editMembers ? (
        <ChangeSchedule
          key={schedule.data.everySeconds}
          everySeconds={schedule.data.everySeconds}
        />
      ) : null}
      <h3>Changes of the schedule</h3>
      <ErrorNotice error={changes.error} />
      {changes.data?.length === 0 ? (
        <p className="empty">The schedule has not been changed.</p>
      ) : null}
      {changes.data && changes.data.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Changed at</th>
              <th>Staff</th>
              <th>From</th>
              <th>To</th>
              <th>Reason code</th>
              <th>Reason</th>
              <th>Reference</th>
            </tr>
          </thead>
          <tbody>
            {changes.data.map((change) => (
              <tr
                key={`${change.changedAt} ${String(change.everySecondsAfter)}`}
              >
                <td>{formatDateTime(change.changedAt)}</td>
                <td>{change.staff}</td>
                <td>{formatEvery(change.everySecondsBefore)}</td>
                <td>{formatEvery(change.everySecondsAfter)}</td>
                <td>
                  {reasonCodeLabels[change.reasonCode] ?? change.reasonCode}
                </td>
                <td>{change.reason}</td>
                <td>{change.reference ?? "-"}</td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
    </section>
  );
}

function payoutStatusOf(value: string | null): PayoutStatus {
  return payoutStatuses.find((status) => status === value) ?? "UNCONFIRMED";
}

function actionsOf(payout: Payout): PayoutAction[] {
  if (payout.payoutStatus === "PAID_DESPITE_REFUSAL")
    return payout.acknowledgedAt === null ? ["acknowledge"] : [];
  if (payout.payoutStatus === "CLOSED_BUT_PAID") {
    return payout.acknowledgedAt === null
      ? ["acknowledge-closed-but-paid"]
      : [];
  }
  if (!payout.lastAttempt || payout.paymentStatus !== "PAID") return [];
  switch (payout.payoutStatus) {
    case "UNCONFIRMED":
    case "PROCESSING":
      return ["ask-again"];
    case "NEEDS_REVIEW":
      return ["ask-again", "close-as-paid", "close-as-not-paid"];
    case "REFUSED":
      return ["new-attempt"];
    default:
      return [];
  }
}

function EvidenceForm({
  subject,
  buttons,
  pending,
  onAct,
}: {
  subject: string;
  buttons: { key: string; label: string; needsReference?: boolean }[];
  pending: boolean;
  onAct: (key: string, evidence: Evidence) => void;
}) {
  const [reasonCode, setReasonCode] = useState<ReasonCode>("SYSTEM_FAULT");
  const [reason, setReason] = useState("");
  const [reference, setReference] = useState("");
  return (
    <div className="stack">
      <label>
        Reason code for {subject}
        <select
          value={reasonCode}
          onChange={(event) => {
            setReasonCode(event.target.value as ReasonCode);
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
            setReason(event.target.value);
          }}
        />
      </label>
      <label>
        Reference for {subject}
        <input
          value={reference}
          maxLength={200}
          onChange={(event) => {
            setReference(event.target.value);
          }}
        />
      </label>
      <div className="toolbar">
        {buttons.map((button) => (
          <button
            key={button.key}
            type="button"
            disabled={
              pending ||
              reason.trim() === "" ||
              (button.needsReference === true && reference.trim() === "")
            }
            onClick={() => {
              onAct(button.key, {
                reasonCode,
                reason: reason.trim(),
                reference: reference.trim(),
              });
              setReason("");
              setReference("");
            }}
          >
            {button.label}
          </button>
        ))}
      </div>
    </div>
  );
}

function Act({ payout, actions }: { payout: Payout; actions: PayoutAction[] }) {
  const queryClient = useQueryClient();
  const act = useMutation({
    mutationFn: actOnPayout,
    onSettled: () => {
      void queryClient.invalidateQueries({ queryKey: ["payouts"] });
      void queryClient.invalidateQueries({ queryKey: ["unpaid-payments"] });
    },
  });
  return (
    <div className="stack">
      <EvidenceForm
        subject={payout.requestId}
        buttons={actions.map((action) => ({
          key: action,
          label: actionLabels[action],
          needsReference: action === "acknowledge-closed-but-paid",
        }))}
        pending={act.isPending}
        onAct={(action, evidence) => {
          act.mutate({
            ...evidence,
            payoutId: payout.payoutId,
            action: action as PayoutAction,
          });
        }}
      />
      {act.data ? (
        <p className="notice notice-success" role="status">
          {isApproval(act.data)
            ? waitingFor(act.data)
            : `${answers[act.data.payoutStatus] ?? act.data.payoutStatus} The payment is ${act.data.paymentStatus}.`}
        </p>
      ) : null}
      <ErrorNotice error={act.error} />
    </div>
  );
}

function SettleAgain({ payment }: { payment: UnpaidPayment }) {
  const queryClient = useQueryClient();
  const settle = useMutation({
    mutationFn: settleAgain,
    onSettled: () => {
      void queryClient.invalidateQueries({ queryKey: ["payouts"] });
      void queryClient.invalidateQueries({ queryKey: ["unpaid-payments"] });
    },
  });
  return (
    <div className="stack">
      <EvidenceForm
        subject={`payment ${String(payment.paymentId)}`}
        buttons={[{ key: "settle-again", label: "Settle again" }]}
        pending={settle.isPending}
        onAct={(_, evidence) => {
          settle.mutate({ ...evidence, paymentId: payment.paymentId });
        }}
      />
      {settle.data ? (
        <p className="notice notice-success" role="status">
          The payment is {settle.data.paymentStatus}.
        </p>
      ) : null}
      <ErrorNotice error={settle.error} />
    </div>
  );
}

function UnpaidPayments() {
  const { editMembers } = useAccess();
  const unpaid = useQuery({
    queryKey: ["unpaid-payments"],
    queryFn: findUnpaidPayments,
  });
  const [params, setParams] = useSearchParams();
  const reason = params.get("reason") ?? "";
  const page = pageOf(params.get("page"));
  const payments = unpaid.data ?? [];
  const found = reason
    ? payments.filter((payment) => payment.reason === reason)
    : payments;
  const pages = pageCount(found.length);
  const shown = rowsOfPage(found, page);
  const open = (nextReason: string, nextPage: number) => {
    const next = new URLSearchParams(params);
    next.delete("reason");
    next.delete("page");
    if (nextReason) next.set("reason", nextReason);
    if (nextPage > 1) next.set("page", String(nextPage));
    setParams(next);
  };
  return (
    <section aria-labelledby="unpaid-payments">
      <h2 id="unpaid-payments">Paid payments not paid out</h2>
      <p className="summary">
        Every paid payment that no settlement run has paid out to its merchant,
        with the reason it waits. A payment leaves this list once it is settled.
        The alert PaidPaymentNotPaidOut fires when one has waited an hour,
        except for a merchant that is switched off, which waits here only. Once
        the cause of a refusal of the ledger is fixed, an operator settles the
        payment again with a reason.
      </p>
      <ErrorNotice error={unpaid.error} />
      {unpaid.data?.length === 0 ? (
        <p className="empty">Every paid payment is paid out.</p>
      ) : null}
      {payments.length > 0 ? (
        <>
          <div className="toolbar">
            <label>
              Reason
              <select
                value={reason}
                onChange={(event) => {
                  open(event.target.value, 1);
                }}
              >
                <option value="">Every reason ({payments.length})</option>
                {Object.entries(reasons).map(([code, label]) => (
                  <option key={code} value={code}>
                    {label} (
                    {
                      payments.filter((payment) => payment.reason === code)
                        .length
                    }
                    )
                  </option>
                ))}
              </select>
            </label>
          </div>
          {found.length === 0 ? (
            <p className="empty">No payment waits for this reason.</p>
          ) : null}
          {found.length > 0 && shown.length === 0 ? (
            <PastLastPage
              page={page}
              pages={pages}
              onOpen={(nextPage) => {
                open(reason, nextPage);
              }}
            />
          ) : null}
          {shown.length > 0 ? (
            <>
              <table>
                <thead>
                  <tr>
                    <th>Payment</th>
                    <th>Merchant</th>
                    <th>Payout</th>
                    <th>Paid at</th>
                    <th>Waiting</th>
                    <th>Reason</th>
                    <th>Last payout</th>
                    {editMembers ? <th>Payment action</th> : null}
                  </tr>
                </thead>
                <tbody>
                  {shown.map((payment) => (
                    <tr key={payment.paymentId}>
                      <td>#{payment.paymentId}</td>
                      <td>
                        <Link
                          to={`/members/${encodeURIComponent(payment.franchiseId)}`}
                        >
                          {payment.franchiseId}
                        </Link>
                      </td>
                      <td>{formatWon(payment.amount)}</td>
                      <td>{formatDateTime(payment.paidAt)}</td>
                      <td>{formatWaiting(payment.waitingSeconds)}</td>
                      <td>{reasons[payment.reason] ?? payment.reason}</td>
                      <td>
                        {payment.payoutId === null
                          ? "None"
                          : `Payout ${String(payment.payoutId)}, ${payment.payoutStatus ?? ""}`}
                      </td>
                      {editMembers ? (
                        <td>
                          {ledgerReasons.has(payment.reason) ? (
                            <SettleAgain payment={payment} />
                          ) : null}
                        </td>
                      ) : null}
                    </tr>
                  ))}
                </tbody>
              </table>
              <Pager
                page={page}
                pages={pages}
                onOpen={(nextPage) => {
                  open(reason, nextPage);
                }}
              />
            </>
          ) : null}
        </>
      ) : null}
    </section>
  );
}

function PayoutsOfStatus() {
  const { editMembers } = useAccess();
  const [params, setParams] = useSearchParams();
  const status = payoutStatusOf(params.get("status"));
  const payouts = useQuery({
    queryKey: ["payouts", status],
    queryFn: () => findPayouts(status),
  });
  const rows = payouts.data ?? [];
  const acts =
    editMembers && rows.some((payout) => actionsOf(payout).length > 0);
  return (
    <section aria-labelledby="payouts-of-status">
      <h2 id="payouts-of-status">Payouts by status</h2>
      <p className="summary">
        The newest 200 payouts of a status. A payout is one transfer to the bank
        account of a merchant, under one request id. Asking the bank again asks
        about that request id and sends nothing. A new attempt follows only a
        payout the bank never received or refused without moving the money. A
        payout that needs review is closed as paid or as not paid with the
        evidence in its reference, after the bank is asked once more. A refusal
        whose money moved stays flagged until it is acknowledged, and so does a
        payout the bank paid after a person closed it as not paid without the
        bank, which needs the reference of the evidence. Every action is
        recorded with its reason code, reason and reference.
      </p>
      <div className="toolbar">
        <label>
          Payout status
          <select
            value={status}
            onChange={(event) => {
              const next = new URLSearchParams(params);
              next.set("status", event.target.value);
              setParams(next);
            }}
          >
            {payoutStatuses.map((each) => (
              <option key={each} value={each}>
                {statusLabels[each]}
              </option>
            ))}
          </select>
        </label>
      </div>
      <ErrorNotice error={payouts.error} />
      {payouts.data?.length === 0 ? (
        <p className="empty">No payout has this status.</p>
      ) : null}
      {rows.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Payout</th>
              <th>Payment</th>
              <th>Merchant</th>
              <th>Amount</th>
              <th>Account</th>
              <th>Requested</th>
              <th>Answered</th>
              <th>Refusal</th>
              <th>Closed as not paid</th>
              <th>Payment status</th>
              {acts ? <th>Payout action</th> : null}
            </tr>
          </thead>
          <tbody>
            {rows.map((payout) => (
              <tr key={payout.payoutId}>
                <td>{payout.requestId}</td>
                <td>
                  #{payout.paymentId}, attempt {payout.attempt}
                </td>
                <td>
                  <Link
                    to={`/members/${encodeURIComponent(payout.merchantId)}`}
                  >
                    {payout.merchantId}
                  </Link>
                </td>
                <td>{formatWon(payout.amount)}</td>
                <td>
                  {payout.bankName} {payout.bankAccountNumber}
                </td>
                <td>{formatDateTime(payout.requestedAt)}</td>
                <td>
                  {payout.answeredAt === null
                    ? `Not yet, ${formatWaiting(payout.waitingSeconds)}`
                    : formatDateTime(payout.answeredAt)}
                </td>
                <td>
                  {payout.refusalCode === null
                    ? "None"
                    : `${payout.refusalCode}: ${payout.refusalMessage ?? ""}`}
                </td>
                <td>
                  {payout.outcome === null
                    ? "-"
                    : (outcomes[payout.outcome] ?? payout.outcome)}
                </td>
                <td>
                  {payout.lastAttempt
                    ? payout.paymentStatus
                    : `${payout.paymentStatus}, a later attempt followed`}
                </td>
                {acts ? (
                  <td>
                    {actionsOf(payout).length > 0 ? (
                      <Act payout={payout} actions={actionsOf(payout)} />
                    ) : null}
                    {payout.acknowledgedAt === null
                      ? null
                      : `Acknowledged ${formatDateTime(payout.acknowledgedAt)}`}
                  </td>
                ) : null}
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
    </section>
  );
}

export function Payouts() {
  const queryClient = useQueryClient();
  return (
    <>
      <div className="heading-row">
        <h1>Payouts</h1>
        <button
          type="button"
          onClick={() => {
            void queryClient.invalidateQueries({
              queryKey: ["unpaid-payments"],
            });
            void queryClient.invalidateQueries({ queryKey: ["payouts"] });
            void queryClient.invalidateQueries({
              queryKey: ["reconcile-schedule"],
            });
          }}
        >
          Refresh
        </button>
      </div>
      <UnpaidPayments />
      <PayoutsOfStatus />
      <ReconcileSchedule />
    </>
  );
}
