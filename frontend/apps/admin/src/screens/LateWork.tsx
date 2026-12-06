import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime } from '@jaypay/ui/format'
import { useQuery } from '@tanstack/react-query'
import { findLateWork, type LateDeadline } from '../api/lateWork'

function times(attempts: number) {
  return `${String(attempts)} ${attempts === 1 ? 'time' : 'times'}`
}

function tried(deadline: LateDeadline) {
  if (deadline.failed) return `${times(deadline.attempts)}, never runs again`
  return deadline.attempts === 0 ? 'Not yet' : `${times(deadline.attempts)}, tried again`
}

export function LateWork() {
  const work = useQuery({ queryKey: ['late-work'], queryFn: findLateWork })
  const deadlines = work.data?.deadlines ?? []
  const messages = work.data?.messages ?? []
  return (
    <>
      <h2>Top-ups that wait</h2>
      <p className="summary">
        Work of the top-up saga that is more than a minute late, the oldest first and at most 100 of each. A deadline
        ends a top-up that got no answer, or asks the bank again about a rollback. A message is a call to
        membership-service or banking-service, or a credited top-up on its way to Kafka. Both are tried again without
        an end, so nothing is done here: one that stays on this list keeps failing for the reason in its last error,
        and that reason has to go away.
      </p>
      <ErrorNotice error={work.error} />
      <h3>Late deadlines</h3>
      {work.data && deadlines.length === 0 ? <p className="empty">No deadline of a top-up is late.</p> : null}
      {deadlines.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Top-up</th>
              <th>Kind</th>
              <th>Due since</th>
              <th>Run</th>
              <th>Last error</th>
            </tr>
          </thead>
          <tbody>
            {deadlines.map((deadline) => (
              <tr key={deadline.deadlineId}>
                <td>{deadline.requestId ?? `Not known, deadline ${deadline.deadlineId}`}</td>
                <td>{deadline.kind}</td>
                <td>{formatDateTime(deadline.dueAt)}</td>
                <td>{tried(deadline)}</td>
                <td>{deadline.lastError ?? 'None'}</td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      <h3>Waiting messages</h3>
      {work.data && messages.length === 0 ? <p className="empty">No message of a top-up waits.</p> : null}
      {messages.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Top-up</th>
              <th>Kind</th>
              <th>Waiting since</th>
              <th>Sent</th>
              <th>Last error</th>
            </tr>
          </thead>
          <tbody>
            {messages.map((message) => (
              <tr key={message.messageId}>
                <td>{message.requestId ?? `Not known, message ${message.messageId}`}</td>
                <td>{message.kind}</td>
                <td>{formatDateTime(message.publishedAt)}</td>
                <td>{message.attempts === 0 ? 'Not yet' : times(message.attempts)}</td>
                <td>{message.lastError ?? 'None'}</td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
    </>
  )
}
