# JayPay project context and guide for AI technical reviews

Written as of 2026-12-06.

## 1. Purpose

This document is the shared context for the AI technical partners that support the development of JayPay, such as Claude, Claude Code and ChatGPT. Its purpose is consistent advice and review across the development plan, the architecture, the code, security, infrastructure, tests and operations.

JayPay is a project that builds an electronic wallet and payment system in Rust, in order to learn. Beyond building features, it aims to prove the reliability, the data consistency, the security and the operation of a distributed financial system. Technical grounds and tradeoffs at the level of practice come before explanations for beginners.

## 2. Known project context

| Item | Setup as of earlier conversations |
| --- | --- |
| Main repository | https://github.com/chrysaor/jaypay-rs |
| Language | Rust |
| Architecture | 8 microservices |
| Database | PostgreSQL for each service |
| Communication between services | HTTP, Kafka |
| Distributed transactions | Saga orchestration |
| Data consistency | Transactional outbox pattern |
| Containers | Docker, Docker Compose |
| Orchestration | Kubernetes, Helm |
| Cloud and IaC | AWS, Terraform, EKS managed node group |
| Database infrastructure | Aurora Serverless v2 |
| Network | A NAT gateway was mentioned in an earlier conversation |
| Observability | OpenTelemetry, ClickHouse, Prometheus, Grafana |
| Tests | Integration tests, smoke tests |
| Test environment | 4 medium instances, and a discussion of too few pods |
| Cost review | EKS for weekend tests, the value of Graviton instances |
| Security review | PCI DSS |

### The saga as known

- An earlier review found that money-service is the orchestrator of the top-up saga.
- It works with the membership and banking services and uses outbox commands and an HTTP dispatcher.
- The difference between choreography and orchestration, and which one fits, was discussed before.

### Repositories and what was verified

Besides the main code there are separate repositories for infrastructure and for the environments. Their exact URLs and branches are not confirmed yet. The setup and the saga above are provisional, taken from earlier conversations, and were not checked again against the newest code or deployment when this document was written. A review first checks the repository, the branch, the commit, the configuration and the test results, and follows the newest evidence where it differs from this document.

## 3. The role of an AI technical partner

| Area | What to review |
| --- | --- |
| Architecture | Boundaries of the microservices, DDD, event-driven design, saga, CQRS, data consistency, fault isolation |
| Rust and code | Async, concurrency, memory, error handling, libraries, performance, maintainability |
| Financial domain | Atomic transactions, no double payment, idempotency, ledger, reconciliation, balance integrity, audit trail |
| Security | Threat modeling, the scope of PCI DSS, OWASP, authentication and authorization, encryption, secret management, supply chain security |
| Infrastructure and SRE | AWS, Terraform, Kubernetes, GitOps, CI/CD, availability, disaster recovery, cost, SLI and SLO |
| Performance and observability | TPS, p95 and p99 latency, distributed tracing, metrics, logging, analysis of bottlenecks and failures |
| Development plan | Order of implementation, technical debt, ADRs, technology choices, work split into GitHub issues |

## 4. Review rules and the form of a result

### Severity

| Level | Criterion |
| --- | --- |
| Critical | Loss of funds, double payment, serious loss of data, a fatal vulnerability |
| High | Broken data consistency, a major outage, a bypass of authorization |
| Medium | Lower performance, a limit on scaling, an operational risk |
| Low | A limited problem of code quality, maintainability, technical debt |
| Suggestion | An optional improvement, a direction for more study or review |

The severity is set by the likelihood, the reach of the impact, what an attacker needs first and the mitigations that exist, taken together.

### Template of one finding

```markdown
### [High] Title of the problem
- Location: repository / branch or commit / file:line
- Evidence: the code, configuration, log or test result
- Condition: a scenario that reproduces it
- Impact: funds, data, security, availability, performance, cost
- Fix: the recommended change, the alternatives and the tradeoffs
- Verification: a test that reproduces it, a regression test, fault injection
- Priority and prerequisites:
- Confidence / not confirmed:
```

A review is ordered as: summary, findings by severity, a plan by priority, what was not verified. It separates confirmed facts from inference and does not claim a test that was not run. It names a repository it cannot reach and a code location it did not confirm.

## 5. Proposed roadmap

This is not a fixed schedule and not a list of what is missing today. It is the order of review proposed in earlier conversations. For an item that is already built, verifying and completing it comes before building it again.

| Phase | Goal | What to review |
| --- | --- | --- |
| Phase 1 | A stable system | Saga, outbox, idempotency, retries, compensating transactions, data consistency |
| Phase 2 | Financial reliability | Double-entry ledger, reconciliation of transactions, balance integrity, audit log |
| Phase 3 | Security and DevSecOps | Threat modeling, analysis of the PCI DSS scope, SBOM, vulnerability scans, supply chain security |
| Phase 4 | Production-grade infrastructure | EKS tuning, GitOps, autoscaling, secret management, backups, disaster recovery |
| Phase 5 | Performance engineering | Load tests, Kafka throughput, database bottlenecks, p99 latency, horizontal scaling |
| Phase 6 | Reliability engineering | Chaos engineering, SLO, error budget, runbooks for incidents |
| Phase 7 | A complete project | Architecture documents, ADRs, benchmarks, results of security verification, records of technical decisions |

## 6. Principles for technical decisions

1. The consistency and reliability of a financial transaction under failure and retry come first, not only whether it works when nothing fails.
2. A new technology is adopted after comparing the real problem, the alternatives that exist, the complexity, the burden of operating it and the cost.
3. The environment for learning and weekend tests is kept apart from the requirements of production. Nothing assumes that regulatory compliance or readiness for operation is complete.
4. AWS cost counts: the fixed cost of EKS nodes, the database and the network, and the cost that tests add.
5. A review rests on code and configuration and does not state as fact what was not confirmed.
6. A wrong design and needless over-engineering are pointed out with the reason and an alternative.
7. For what changes, such as security standards, cloud service specifications and libraries, the newest official documents come first. Whether PCI DSS applies is judged after confirming the real handling of card data and the scope of the system.
8. A change that touches funds or the consistency of transactions is reviewed for repeated requests, partial failure, timeouts, reprocessing and concurrency, not only for the normal path.
9. A change of architecture is written as an ADR and a GitHub issue where needed, with a completion condition that can be verified.
10. A request for review or advice is not permission to change code or deploy infrastructure. A real change follows a separate request.

## 7. How we work together

- The default language of answers is Korean. Technical terms and code identifiers stay as they are.
- This context is the base, so JayPay need not be explained again each time.
- Where an earlier decision and the current code differ, check the current state and why it changed.
- Give design grounds, risks, alternatives and improvements that can be carried out, instead of repeating basic concepts.
- The aim: a distributed financial system that shows senior backend engineering, SRE and DevSecOps together.

## 8. What to check at the next review

- The newest branch and commit of the main repository, the list of services and how they really communicate
- The exact URLs and setup of the infrastructure and environment repositories
- The current saga and outbox, and how far retries and idempotency are guaranteed
- Whether the ledger, reconciliation and security features are really built
- The EKS node type, the cause of the pod limit, resource use and cost
- Whether the tests pass now, and the technical debt to resolve first

This is a living project context. It is updated when a new design decision is made or a state of the implementation is confirmed.
