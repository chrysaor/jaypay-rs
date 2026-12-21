# Events

The services tell each other what happened through records in Kafka. This page says what a record looks like, which events there are, and what a producer may change. What each message guarantees is in [message-guarantees.md](message-guarantees.md), and what a reader does with a record it does not take is in [flow-states.md](flow-states.md#parked-records).

## The envelope

Every event has the same seven fields around its payload, decision [0108](decisions/archive/0.16.0/0108-every-event-has-one-envelope-with-a-version-and-readers-learn-it-a-release-before-producers-write-it.md).

| Field | Type | What it is |
| --- | --- | --- |
| `id` | `string`, a UUID | The id of this event. A reader that keeps an inbox refuses a second record with the same id |
| `type` | `string` | Which event it is, such as `wallet.recharged` |
| `version` | `integer`, from 1 | The version of the shape of the payload of this type |
| `occurredAt` | `string`, a time in UTC | When it happened, by the clock of the service that says so |
| `flowId` | `string` or `null` | The flow the event belongs to, the id the Event flow page shows |
| `subject` | `string` | The id of what the event is about. It is also the key of the record, so the events of one subject keep their order |
| `payload` | `object` | The fields of this type and version |

```json
{
  "id": "0b0e7d3c-5a55-4e0f-9d53-0d2f6f0c1a11",
  "type": "wallet.recharged",
  "version": 1,
  "occurredAt": "2026-12-08T01:00:00.500Z",
  "flowId": "recharge-7",
  "subject": "42",
  "payload": { "rechargingRequestId": "recharge-7", "membershipId": "42", "amount": 3000, "rechargedAt": "2026-12-08T01:00:00.500Z" }
}
```

The code is `backend/libs/common/src/event.rs`, and the schema is [`docs/events/schemas/envelope.json`](events/schemas/envelope.json).

## The document and the schemas

[`docs/events/asyncapi.json`](events/asyncapi.json) is an AsyncAPI 3.0 document of every topic: its address, the services that write and read it, and its message. The shape of each payload is a JSON Schema file in [`docs/events/schemas/`](events/schemas/), named `<type>.v<version>.json`. A client of another team can be generated from these files.

The gate holds them to the code, decision [0109](decisions/archive/0.16.0/0109-the-schemas-of-the-events-are-files-in-the-repository-and-no-registry-server-runs.md):

- `scripts/verify/events.py`, in the `docs` step, fails when a service writes or reads a topic the document does not name, when the document names one the code does not use, when a schema file is missing or named by nothing, and when the table below differs from the document.
- A test builds a record from the type each producer writes with and validates it against the schema: `tests/event_schemas.rs` of money-service and of the shared library. A producer that writes what the schema refuses fails the build.

After a change of the document, `make events` writes the table below again.

## The events

| Type | Topic | Written by | Read by | `subject` | Newest version | Payload |
| --- | --- | --- | --- | --- | --- | --- |
| `wallet.recharged` | `jaypay.wallet.recharged` | money-service | money-query-service | The member | 1 | `rechargingRequestId`, `membershipId`, `amount`, `rechargedAt`, `messageId` |
| `flow.step` | `jaypay.flow.events` | money-service, payment-service, remittance-service, wallet-service | event-flow-service | The flow id | 1 | `flowType`, `flowId`, `step`, `service`, `outcome`, `reason`, `occurredAt`, `membershipId`, `amount` |
| `ledger.entry-posted` | `jaypay.ledger.entries` | money-service | wallet-service | The entry key | 1 | `entryKey`, `postedAt`, `lines` |

## Where the move to the envelope stands

A reader of release 0.16.0 takes both shapes. A record with `type`, `version` and `payload` is read as an envelope. Any other record is read as its own payload, the shape the producers write today, where `wallet.recharged` carries its id as `messageId` beside the fields and a step has no id. That id is the id of the event `wallet-charged-from-bank` of the wallet, or of the outbox message for a notice the release before published.

`ledger.entry-posted` is the exception: its topic is new and has no reader of the old shape, so it carries the envelope from its first record.

The producers still write the shape without the envelope. They change in the release after 0.16.0, so that the release before the one that writes envelopes can already read them, and a release that is taken back leaves no record in a topic that the running readers cannot read.

## What a producer may change

- **Without a new version**: add a field to the payload that a reader can do without. A reader ignores a field it does not know, in the envelope and in the payload.
- **With a new version**: remove a field, rename one, change its type or its meaning, or add a field a reader cannot do without.
- **Never**: change the seven fields of the envelope, or the meaning of a `type`. Another meaning is another type.

A new version goes out in two releases:

1. The readers learn the new version and keep the old one. `NEWEST_VERSION` of the reader goes up.
2. One release later the producers write it.

A reader keeps a version for one release after the last producer stopped writing it, and for the 7 days a broker keeps a record, so that no record of that version is left in a topic.

## A record a reader cannot read

A record with a version after the newest the reader knows, with another type, with an envelope that lacks a field, or with a payload that does not fit, is parked with that cause and the reader goes on. After the reader was updated, a staff member processes the record again from the Parked records page.

## The tests that hold the shapes

Beside the schema tests above, for each topic a test builds the record from the type the producer writes with and hands it to the function the reader reads with: `tests/shapes.rs` of money-query-service, of event-flow-service and of wallet-service. Each covers the shape of today, the envelope, a field that was added, and a version after the newest. A producer that drops or renames a field fails them.
