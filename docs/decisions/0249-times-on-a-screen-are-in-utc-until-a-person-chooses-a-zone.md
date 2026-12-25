# 0249. Times on a screen are in UTC until a person chooses a zone

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

The services store and answer every instant in UTC, but the sites showed it in the time zone of the browser and did not name it. Two staff members in different places read the same instant differently, and a time on a screen did not match a log or an alert ([#785](https://github.com/chrysaor/jaypay-rs/issues/785)).

## Options

- Keep the zone of the browser and only name it.
- Show UTC and nothing else.
- Show UTC, and let a person choose a zone the browser keeps.

A choice could be kept with the account of the person instead. That needs a store and a route for one preference.

## Decision

- Every instant is shown in UTC and named, until a person chooses another IANA zone under Times in. The owner decided on UTC on 2026-12-21.
- All sites of JayPay get the setting at once. It is in the menu of the three consoles and at the foot of the pages of a member, as no site has a settings screen.
- The days of the merchant console start at midnight of that zone, so a period and the times in it agree.
- The demo shop shows UTC without a setting. It stands for a company outside JayPay and uses nothing of `@jaypay/ui`.

## What we gave up

A member in Seoul or Tokyo sees a time nine hours behind the clock until they choose their zone, once for each site and browser. A merchant who relied on the days of the browser sees other totals for a day until they choose it.
