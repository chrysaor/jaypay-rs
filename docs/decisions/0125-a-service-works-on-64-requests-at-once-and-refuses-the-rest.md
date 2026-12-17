# 0125. A service works on 64 requests at once and refuses the rest at once

## Release

0.17.0

## Status

accepted

## Context

Under 160 top-ups a second money-service stopped for three to four seconds. Its 10 connections were in use, and each request that came in waited up to 3 seconds for one, the wait of the pool, before it was answered with 503 `DATABASE_BUSY`. About 500 requests waited at once, memory went from 30 MiB to 54 MiB, the kernel killed the process at its limit of 64 MiB, and the service that started again met the same requests and was killed again, 4 times in one run and 24 in another. What made the service stop was not found. It happened without the reader of [#159](https://github.com/chrysaor/jaypay-rs/issues/159) too, [#468](https://github.com/chrysaor/jaypay-rs/issues/468).

Nothing limited how many requests a service held. The owner reviewed five plans and chose to contain the overload first: a limit on the work at once with a refusal at once, before any limit is raised.

## Options

1. A limit on the requests a service works on at once. A request over it is refused at once.
2. The same limit with a queue of a fixed length in front of it.
3. A limit that adjusts itself to the time the requests take.
4. A larger pool and a higher memory limit.
5. A shorter wait of the pool and nothing else.

## Decision

- Option 1, in the shared library, so for every service. `WORK_AT_ONCE`, 64 unless set. A request over it is answered with 503, `{"error": "SERVICE_BUSY"}` and `Retry-After: 1` before the service reads its token or its body, and counted in `http_work_refused_total`.
- The limit counts the work and not the request. Work that `database::on_a_task_of_its_own` moved to a task of its own keeps its place until it ends, also after its caller went away, because a place that a dropped request gave back would let new work in above the limit.
- No queue. A request that would wait in one is a request held in memory, which is what filled it.
- A fixed number first. A limit that adjusts itself needs metrics that can be trusted and a baseline, and neither was there.
- The pool stays at 10 and the memory limit as it is. Both are measured after this, in [#449](https://github.com/chrysaor/jaypay-rs/issues/449).
- The management port is not behind the limit.
- The count of callers that wait for a connection is given back by a guard when the caller is dropped. It was subtracted after the wait, so a caller that was cancelled stayed counted.

## What we gave up

- A burst above 64 requests at once is refused even when the service could have carried it a moment later. No service sends a refused request again, nor the gateway, and of the frontend only the request for a token. The traffic generator of `make load` sends a request that was answered with 503 again, up to three times, 2, 4 and 6 seconds later, so its runs count a refused request as completed when a later try was taken.
- 64 is one number for seven services. It is not measured for any of them.
- A request that is refused does not show in `http_server_requests_seconds`, because it is refused before the request is measured. It shows in `http_work_refused_total` only.
- Nothing is kept back for the work that was already accepted. The steps of a saga, the deadlines and the senders of the outbox wait for a connection in the same line as the requests, behind at most 64 of them.
- A worker that takes a connection straight from the pool is not counted in `db_pool_connections_pending`.

## When to decide again

- When a load run shows that 64 refuses requests a service could have carried, or holds more than its memory limit takes.
- When a worker waits for a connection behind the requests for longer than its lease: then a part of the pool is kept for the workers.
- When callers send refused requests again, [#468](https://github.com/chrysaor/jaypay-rs/issues/468) names it as not in it.

## Links

- [#468](https://github.com/chrysaor/jaypay-rs/issues/468)
- [0098](archive/0051-0100/0098-a-pool-of-ten-connections-per-service-and-a-wait-of-three-seconds.md)
