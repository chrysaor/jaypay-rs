import { StatusBadge } from "@jaypay/ui/StatusBadge";
import { Card } from "@jaypay/ui/Card";
import { ErrorNotice } from "@jaypay/ui/ErrorNotice";
import { readForm } from "@jaypay/ui/form";
import { formatDateTime, formatWon } from "@jaypay/ui/format";
import { useQuery } from "@tanstack/react-query";
import { Link, useSearchParams } from "react-router";
import {
  findFlow,
  findFlows,
  flowTypeLabel,
  flowTypeLabels,
  flowTypeSchema,
  formatGap,
  outcomeSchema,
  stepLabel,
  type FlowDetail,
  type FlowType,
  type Outcome,
} from "../api/eventFlow";
import { CursorPager } from "@jaypay/ui/CursorPager";
import { useMarkTrail } from "@jaypay/ui/trail";

const outcomes: Record<
  Outcome,
  { label: string; tone: "warn" | "ok" | "danger" }
> = {
  IN_PROGRESS: { label: "In progress", tone: "warn" },
  SUCCEEDED: { label: "Succeeded", tone: "ok" },
  FAILED: { label: "Failed", tone: "danger" },
};

const listInterval = 5000;
const flowInterval = 2000;

const clock = new Intl.DateTimeFormat("en-US", { timeStyle: "medium" });

type Selection = { flowType: string; flowId: string };

type View = { type: FlowType | null; status: Outcome | null; q: string };

function searchOf({ type, status, q }: View, selection: Selection | null) {
  return new URLSearchParams({
    ...(type ? { type } : {}),
    ...(status ? { status } : {}),
    ...(q ? { q } : {}),
    ...selection,
  });
}

function withFlow(params: URLSearchParams, selection: Selection) {
  const changed = new URLSearchParams(params);
  changed.set("flowType", selection.flowType);
  changed.set("flowId", selection.flowId);
  return changed;
}

function OutcomeBadge({ outcome }: { outcome: Outcome }) {
  const { label, tone } = outcomes[outcome];
  return <StatusBadge tone={tone}>{label}</StatusBadge>;
}

function Steps({ flow }: { flow: FlowDetail }) {
  return (
    <>
      <p className="muted">
        {flow.status === "IN_PROGRESS"
          ? "New steps appear here as they happen."
          : "This flow has ended."}
      </p>
      <dl className="facts">
        <dt>Type</dt>
        <dd>{flowTypeLabel(flow.flowType)}</dd>
        <dt>Member</dt>
        <dd>
          <Link to={`/members/${encodeURIComponent(flow.membershipId)}`}>
            {flow.membershipId}
          </Link>
        </dd>
        <dt>Amount</dt>
        <dd>{formatWon(flow.amount)}</dd>
        <dt>Status</dt>
        <dd>
          <OutcomeBadge outcome={flow.status} />
        </dd>
        <dt>Started</dt>
        <dd>{formatDateTime(flow.startedAt)}</dd>
      </dl>
      <ol className="timeline" aria-label="Steps">
        {flow.steps.map((step, index) => {
          const previous = flow.steps[index - 1];
          return (
            <li
              key={index}
              className={`step step-${outcomes[step.outcome].tone}`}
            >
              <div className="step-head">
                <strong>{stepLabel(step.step)}</strong>
                <OutcomeBadge outcome={step.outcome} />
              </div>
              <div className="step-meta">
                <span>{step.service}</span>
                <time dateTime={step.occurredAt}>
                  {clock.format(new Date(step.occurredAt))}
                </time>
                {previous ? (
                  <span>{formatGap(previous.occurredAt, step.occurredAt)}</span>
                ) : null}
              </div>
              {step.reason ? (
                <p className="step-reason">{step.reason}</p>
              ) : null}
            </li>
          );
        })}
      </ol>
    </>
  );
}

function Timeline({ flowType, flowId }: Selection) {
  const flow = useQuery({
    queryKey: ["event-flow", flowType, flowId],
    queryFn: () => findFlow(flowType, flowId),
    refetchInterval: (query) =>
      query.state.data?.status === "IN_PROGRESS" ? flowInterval : false,
  });
  return (
    <Card title={flowId}>
      <ErrorNotice error={flow.error} />
      {flow.data ? <Steps flow={flow.data} /> : null}
    </Card>
  );
}

export function EventFlow() {
  const [params, setParams] = useSearchParams();
  const status = outcomeSchema.safeParse(params.get("status")).data ?? null;
  const type = flowTypeSchema.safeParse(params.get("type")).data ?? null;
  const q = params.get("q") ?? "";
  const view = { type, status, q };
  const trail = useMarkTrail();
  const flowType = params.get("flowType");
  const flowId = params.get("flowId");
  const selection = flowType && flowId ? { flowType, flowId } : null;
  const flows = useQuery({
    queryKey: ["event-flows", type, status, q, trail.before],
    queryFn: () =>
      findFlows({ status, flowType: type, q, before: trail.before }),
    refetchInterval: listInterval,
    placeholderData: (previous) => previous,
  });
  const shown = flows.data?.flows ?? [];
  return (
    <>
      <h1>Event flow</h1>
      <p className="summary">
        Top-ups, remittances, payments and settlements, newest first, 20 to a
        page, step by step across the services. The list refreshes every 5
        seconds. The search finds the flows of the chosen type and status whose
        ID holds the text, case ignored, or whose member ID is the text.
      </p>
      <form
        className="toolbar"
        onSubmit={(event) => {
          setParams(
            searchOf({ ...view, q: readForm(event).text("q") }, selection),
          );
        }}
      >
        <label>
          Type
          <select
            value={type ?? ""}
            onChange={(event) => {
              setParams(
                searchOf(
                  {
                    ...view,
                    type:
                      flowTypeSchema.safeParse(event.target.value).data ?? null,
                  },
                  selection,
                ),
              );
            }}
          >
            <option value="">All</option>
            {flowTypeSchema.options.map((flowType) => (
              <option key={flowType} value={flowType}>
                {flowTypeLabels[flowType]}
              </option>
            ))}
          </select>
        </label>
        <label>
          Status
          <select
            value={status ?? ""}
            onChange={(event) => {
              setParams(
                searchOf(
                  {
                    ...view,
                    status:
                      outcomeSchema.safeParse(event.target.value).data ?? null,
                  },
                  selection,
                ),
              );
            }}
          >
            <option value="">All</option>
            {outcomeSchema.options.map((outcome) => (
              <option key={outcome} value={outcome}>
                {outcomes[outcome].label}
              </option>
            ))}
          </select>
        </label>
        <label className="grow">
          Flow or member ID
          <input name="q" defaultValue={q} key={q} />
        </label>
        <button className="primary">Search</button>
      </form>
      <div className="flow-layout">
        <div className="flow-list">
          <ErrorNotice error={flows.error} />
          {flows.data?.flows.length === 0 ? (
            <p className="empty">
              {trail.page > 1
                ? "No flow is left on this page."
                : q
                  ? "No flow matches this search."
                  : type || status
                    ? "No flows match these filters."
                    : "No flows have started yet."}
            </p>
          ) : null}
          {shown.length > 0 ? (
            <>
              <table>
                <thead>
                  <tr>
                    <th>Status</th>
                    <th>Type</th>
                    <th>Flow</th>
                    <th>Amount</th>
                    <th>Last step</th>
                    <th>Started at</th>
                    <th>Member</th>
                  </tr>
                </thead>
                <tbody>
                  {shown.map((flow) => {
                    const chosen =
                      flow.flowType === flowType && flow.flowId === flowId;
                    return (
                      <tr
                        key={`${flow.flowType}/${flow.flowId}`}
                        aria-current={chosen ? "true" : undefined}
                      >
                        <td>
                          <OutcomeBadge outcome={flow.status} />
                        </td>
                        <td>{flowTypeLabel(flow.flowType)}</td>
                        <td>
                          <Link
                            to={`?${withFlow(params, { flowType: flow.flowType, flowId: flow.flowId }).toString()}`}
                          >
                            {flow.flowId}
                          </Link>
                        </td>
                        <td>{formatWon(flow.amount)}</td>
                        <td>{stepLabel(flow.failedStep ?? flow.lastStep)}</td>
                        <td>{formatDateTime(flow.startedAt)}</td>
                        <td>{flow.membershipId}</td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </>
          ) : null}
          <CursorPager
            trail={trail}
            nextBefore={flows.data?.nextBefore}
            busy={flows.isFetching}
          />
        </div>
        {selection ? (
          <Timeline {...selection} />
        ) : (
          <p className="empty">Choose a flow to see its steps.</p>
        )}
      </div>
    </>
  );
}
