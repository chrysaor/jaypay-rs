# 0343. Staff see each alert in one area and retain the checks behind it

## Release

0.24.0 (unreleased)

## Status

accepted for staged implementation on 2027-01-02. Only the inventory and its verification are in this change.

## Context

The 111 alerts at f73004a2 include several explanations for a single incident. A severity does not establish that money moved wrongly or that an operation has stopped for everyone. One missed scrape cannot establish recovery. Staff need the underlying evidence and the person handling it even when the browser reconnects.

## Options

Grouping messages in Alertmanager costs little but gives no durable ownership or replay. A separate broker adds operational work and cannot replace history the source never recorded. A small operations API can keep one shared view while Alertmanager keeps delivering independently.

## Decision

Keep every evaluation and give it one primary display area. Check the [inventory](../alert-areas.json) in the chart gate. Leave routing unchanged until a shadow comparison proves which signals confirm wrong movement or a global stop.

Build the operations API separately from money services. Keep episodes, assignment, audit and the replay cursor in one database transaction. Fence stale collectors. A missing source leaves open problems visible with unknown coverage. Recheck permissions on assignment, streaming and replay. On an expired cursor or a new history epoch, show the gap and reload the snapshot.

## What we gave up

The projection needs a connection budget, backups and monitoring. Seven days of planned replay covers only committed observations in that window. A poller can miss a brief incident during an outage.

## When to decide again

Revisit retention before rollout if operators require a longer history. Stop the rollout on a false clearance, lost committed update, conflicting owner or missed urgent signal. Restore the original routing before turning off the new page and collector.

## Links

- [Reviewed design, alternatives and acceptance tests](https://github.com/chrysaor/jaypay-rs/issues/939)
- [Current alerts and delivery](../alerts.md)
