# 0102. A NAT gateway in each zone

## Release

0.16.0 (unreleased)

## Status

accepted

## Context

The module `network` created one NAT gateway in the public subnet of the first zone and one route table for every private subnet. `infra/terraform/README.md` called it the price of a first run, not of production: the gateway costs by the hour.

- A node of the second zone left through the first zone. When the first zone failed, no private subnet reached anything outside: no image was pulled and no AWS API was called from either zone.
- The traffic of the second zone crossed a zone on its way out.

The owner decided in [#411](https://github.com/chrysaor/jaypay-rs/issues/411) that an environment runs for a short time and is turned off after, so it is built like one that stays.

## Decision

- Each zone has a NAT gateway with its address in its public subnet.
- Each private subnet has a route table of its own, whose route to the internet names the NAT gateway of the same zone.
- The module has no setting for a single gateway.

## What we gave up

- One more NAT gateway and one more address cost by the hour for each zone after the first.
- An environment that already holds the single gateway replaces it, its address and the private route table on the next apply, and its private subnets have no way out while that happens. No environment holds one today.
