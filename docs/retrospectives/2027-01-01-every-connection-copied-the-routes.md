# Every connection copied the routes of its service

## What happened

payment-service, remittance-service and money-service reached their memory limit of 64 MiB under load and started again, on 2026-12-09 at 160 payments and 320 remittances a second. The requests they held got no answer. The limit of 64 requests at once hid it from 2026-12-11 on, and the cause stayed: 320 idle connections and no request made payment-service start again.

## Cause

`server.rs` gave the router itself to `axum::serve`. axum then makes the service of each connection by cloning the router, and that clone is a copy of every route and its handler as long as the router is not shared. It stays until the connection closes. The cost grows with the routes of a service, about 73 KiB for remittance-service and 208 KiB for payment-service.

## Fix

The router is turned into its make service once, with `into_make_service`, and a connection clones a pointer to it. A connection takes about 18 KiB in every service.

## Why the checks missed it

The tests call `axum::serve` themselves and never went through `server.rs`. The load runs reported the memory of a container and not what held it, and after the limit of requests they no longer reached 64 MiB. Nobody opened connections without requests.

## What changed so it is caught next time

The part of `server.rs` that answers a listener is a function of its own, and `tests/connections.rs` of the shared library counts how many handlers a connection copies with 60 routes. It counted 64 before the fix.

`make load` itself had stopped working when the traffic script got an argument the load script did not pass. A test now starts the traffic with the arguments of a load run.
