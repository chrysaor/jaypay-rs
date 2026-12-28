# A Dev replay passed without payment traffic

## What happened

In a simulated Dev rollout, the report declared 200 requests per revision. Both revisions had flat request counters throughout the window. The replay returned PASS. It also passed when just one revision was idle or its counters increased only for unrelated methods or routes.

## Cause

The observer checked that request counters never decreased and that their sample timestamps matched successful scrapes. A flat counter met both checks, regardless of its starting value.

## Fix

Require a counter increase within one series on at least one replica of each revision for `POST /payment/request` or `POST /payment/checkout/{sessionId}/approve`. Either route can show an attempt at any HTTP status. Idle replicas still need complete scrape coverage. A reported financial error takes priority and returns STOP. The [rehearsal procedure](../runbooks/rollout-dev.md) describes the separate checks for payment counts, reconciliation and rollback.

## Why the checks missed it

The successful fixture used flat counters. The tests covered missed samples and resets while allowing a window without observed payment attempts.

## What changed so it is caught next time

The successful fixture now shows an increase within the window. Tests cover idle revisions, an idle replica within an active revision, both route templates, unrelated traffic and financial STOP priority.
