import { useEvidence } from '@jaypay/ui/evidence'
import { EvidenceFields } from '@jaypay/ui/EvidenceFields'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { Sending } from '@jaypay/ui/Sending'
import { formatDateTime } from '@jaypay/ui/format'
import { QueuePager } from '@jaypay/ui/QueuePager'
import { useQueueMark } from '@jaypay/ui/queueMark'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { endParkedRecord, findParkedRecords, parkedPlaces, type ParkedPlace, type ParkedRecord } from '../api/parked'
import { reasonCodes, type ReasonCode } from '../api/remittanceReview'
import { useAccess } from '../permissions'

function EndParked({ place, record }: { place: ParkedPlace; record: ParkedRecord }) {
  const queryClient = useQueryClient()
  const evidence = useEvidence<ReasonCode>('OTHER')
  const end = useMutation({
    mutationFn: endParkedRecord,
    onSettled: () => queryClient.invalidateQueries({ queryKey: ['parked-records', place] }),
  })
  const subject = `record ${record.topic}/${String(record.partition)}/${String(record.offset)}`
  const send = (ending: 'process-again' | 'close') => {
    end.mutate({
      place,
      ending,
      topic: record.topic,
      partition: record.partition,
      offset: record.offset,
      ...evidence.taken(),
    })
  }
  const unready = end.isPending || !evidence.given
  return (
    <div className="stack">
      <EvidenceFields subject={subject} codes={reasonCodes} evidence={evidence} referenceLabel="Evidence" />
      <button
        type="button"
        disabled={unready}
        onClick={() => {
          send('process-again')
        }}
      >
        Process again
      </button>
      <button
        type="button"
        disabled={unready}
        onClick={() => {
          send('close')
        }}
      >
        Close without processing
      </button>
      <Sending pending={end.isPending} />
      <ErrorNotice error={end.error} />
    </div>
  )
}

function Reader({ place }: { place: ParkedPlace }) {
  const { editMembers } = useAccess()
  const mark = useQueueMark(`${place}After`)
  const parked = useQuery({
    queryKey: ['parked-records', place, mark.after],
    queryFn: () => findParkedRecords(place, mark.after),
    placeholderData: (previous) => previous,
  })
  const records = parked.data?.records ?? []
  const reader = parkedPlaces[place].reader
  return (
    <section aria-label={reader}>
      <h2>{reader}</h2>
      <ErrorNotice error={parked.error} />
      {parked.data && parked.data.total === 0 ? <p className="empty">No record of {reader} is parked.</p> : null}
      {parked.data && parked.data.total > 0 ? (
        <p role="status">
          {parked.data.total} records of {reader} are parked, the oldest first, so what it shows is incomplete.
        </p>
      ) : null}
      {records.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Topic</th>
              <th>Partition</th>
              <th>Offset</th>
              <th>Record</th>
              <th>Why it is parked</th>
              <th>Tries</th>
              <th>Parked at</th>
              {editMembers ? <th>Action</th> : null}
            </tr>
          </thead>
          <tbody>
            {records.map((record) => (
              <tr key={`${record.topic}/${String(record.partition)}/${String(record.offset)}`}>
                <td>{record.topic}</td>
                <td>{record.partition}</td>
                <td>{record.offset}</td>
                <td>
                  <code>{record.value}</code>
                </td>
                <td>{record.error}</td>
                <td>{record.tries}</td>
                <td>{formatDateTime(record.parkedAt)}</td>
                {editMembers ? (
                  <td>
                    <EndParked place={place} record={record} />
                  </td>
                ) : null}
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      <QueuePager mark={mark} nextAfter={parked.data?.nextAfter} busy={parked.isFetching} label={`Pages of the records ${reader} parked`} />
    </section>
  )
}

export function ParkedRecords() {
  return (
    <>
      <h1>Parked records</h1>
      <p className="summary">
        A Kafka record that its handler does not take is parked here, and the reader goes on to the next record. Process it
        again after the cause is fixed, or close it with a reason.
      </p>
      <Reader place="money-query" />
      <Reader place="event-flow" />
    </>
  )
}
