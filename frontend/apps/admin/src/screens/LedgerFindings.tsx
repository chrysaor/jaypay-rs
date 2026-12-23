import { CursorPager } from '@jaypay/ui/CursorPager'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime } from '@jaypay/ui/format'
import { wordsOf } from '@jaypay/ui/words'
import type { ReactNode } from 'react'
import { ActionTaken } from './FindingActions'
import type { Acted, Found, LedgerCheck, ShownFindings } from './ledgerCheck'

function Side({ now, accepted }: { now: string | null; accepted: { value: string | null } | null }) {
  const shown = now ?? 'Nothing'
  if (accepted === null) return <td className="evidence">{shown}</td>
  return (
    <td className="evidence">
      <strong>Now</strong>
      <div>{shown}</div>
      <strong>Accepted</strong>
      <div>{accepted.value ?? 'Nothing'}</div>
    </td>
  )
}

type FindingsProps<F extends Found<A>, A extends Acted> = {
  check: LedgerCheck<F, A>
  title: string
  summary: string
  empty: string | null
  pagesOf: string
  shown: ShownFindings<F>
  newestEnded: { passId: number } | undefined
  history?: (finding: F) => ReactNode
  act?: (finding: F) => ReactNode
}

export function Findings<F extends Found<A>, A extends Acted>({
  check,
  title,
  summary,
  empty,
  pagesOf,
  shown,
  newestEnded,
  history,
  act,
}: FindingsProps<F, A>) {
  const { trail, listed, findings } = shown
  return (
    <section aria-label={title}>
      <h2>{title}</h2>
      <p className="summary">{summary}</p>
      <ErrorNotice error={listed.error} />
      {listed.data && findings.length === 0 && empty !== null ? (
        <p className="empty">{trail.before === null ? empty : 'No finding is left on this page. Newer pages may still hold some.'}</p>
      ) : null}
      {findings.length > 0 ? (
        <div className="table-scroll">
          <table>
            <thead>
              <tr>
                <th>Finding</th>
                <th>{check.service}</th>
                <th>Ledger</th>
                {history ? <th>Last action</th> : null}
                {act ? <th>Action</th> : null}
              </tr>
            </thead>
            <tbody>
              {findings.map((finding) => {
                const last = finding.lastAction
                const changed = finding.state === 'OPEN' && last?.action === 'ACCEPT' ? last : null
                return (
                  <tr key={finding.findingId}>
                    <td className="evidence">
                      <div>{finding.findingId}</div>
                      {check.nameOf(finding)}
                      <div>{wordsOf(check.kinds, finding.kind)}</div>
                      {changed ? <strong>Changed after it was accepted</strong> : null}
                      <div>Passes that saw it: {finding.passesSeen}</div>
                      <div>
                        First: pass {finding.firstPassId}, {formatDateTime(finding.firstSeenAt)}
                      </div>
                      <div>
                        Last: pass {finding.lastPassId}, {formatDateTime(finding.lastSeenAt)}
                      </div>
                      {newestEnded && finding.lastPassId < newestEnded.passId ? (
                        <strong>Pass {newestEnded.passId}, the newest that ended, did not see it</strong>
                      ) : null}
                    </td>
                    <Side now={check.serviceSide(finding)} accepted={changed && { value: check.serviceSide(changed) }} />
                    <Side now={finding.ledger} accepted={changed && { value: changed.ledger }} />
                    {history ? (
                      <td className="evidence">
                        {last === null ? 'None' : <ActionTaken taken={last} />}
                        <div>{history(finding)}</div>
                      </td>
                    ) : null}
                    {act ? <td className="evidence">{act(finding)}</td> : null}
                  </tr>
                )
              })}
            </tbody>
          </table>
        </div>
      ) : null}
      <CursorPager trail={trail} nextBefore={listed.data?.nextBefore} busy={listed.isFetching} label={`Pages of ${pagesOf}`} />
    </section>
  )
}
