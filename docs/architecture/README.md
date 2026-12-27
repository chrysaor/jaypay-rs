# Architecture

Eight views of JayPay. Each view is the entrance to one concern: it says where the system stands, what is missing, where it is going and how it got here, and it links to the document that holds the detail. A view does not repeat an API field, a runbook or the profile of a service.

The views are written in English here, in Korean in [ko/](ko/README.md) and in Japanese in [ja/](ja/README.md). When they differ, the English one is right.

## Software architecture

| View | What it answers |
| --- | --- |
| [System](system.md) | Which services there are, where their boundaries are and how a request moves through them. |
| [Data and events](data-and-events.md) | Where the record of the money is, who owns which data and what a message guarantees. |

## Platform engineering

| View | What it answers |
| --- | --- |
| [DevOps](devops.md) | How a change is checked, built, released, deployed and taken back. |
| [Infrastructure](infrastructure.md) | What runs where: the local stacks, the cluster and what Terraform creates on AWS. |
| [Operations](operations.md) | What is observed, which alert reaches whom and what an operator does. |

## Governance and assurance

| View | What it answers |
| --- | --- |
| [Security](security.md) | Who may do what, where trust ends and what guards the supply chain. |
| [Quality](quality.md) | What is tested how, and which claim has which evidence. |
| [Risks](risks.md) | The known limits, what is left open and the issue that closes each. |

## The target we build toward

On 2026-12-09 the owner set the target of JayPay: an event-driven financial platform with the ledger at its centre. Its review led to decisions [0116](../decisions/archive/0.17.0/0116-the-delivery-of-the-facts-of-the-ledger-is-checked-by-the-ids-of-the-events-not-by-their-count.md) to [0119](../decisions/archive/0.17.0/0119-a-credit-that-is-not-known-alerts-after-five-minutes-and-is-reviewed-by-a-person-after-thirty-and-the-inquiry-goes-on.md), on top of [0087](../decisions/archive/0.16.0/0087-money-service-becomes-the-ledger-and-the-journal-is-the-authority.md). Development builds toward it: a new design and a new issue follow it, and a choice that departs from it says why in its issue or its decision record. The Target Architecture of each view holds the part of it that the view covers, and its Assessment says how far the code is.

```mermaid
flowchart LR
  subgraph flows[Transaction workflows]
    topup[Top-up]
    payment[Payment]
    remittance[Remittance]
    settlement[Settlement]
    card[Card]
    refund[Refund]
  end
  subgraph ledger[Ledger service]
    journal[Journal, balances, holds, outbox]
  end
  kafka[(Kafka: facts of the ledger)]
  subgraph readers[Independent readers]
    reporting[Read models and reports]
    reconciliation[Reconciliation]
    risk[Risk]
    webhook[Webhooks]
    notification[Notifications]
    assistant[Operations assistant]
  end
  flows -->|idempotent HTTP command| ledger
  ledger -->|posted fact| kafka
  kafka --> readers
```

Target, not current.

- **Workflows** run the steps of a business flow and keep its state. They never change a balance themselves.
- **The ledger** is the one boundary of strong consistency: the journal is the authority for money that moved, and a balance row and a hold change in the transaction of their entry. The same command, by its identity, gets the same result, and the identity and the result are kept as long as the financial record.
- **Kafka** carries the facts that the ledger committed, through its outbox. A message never approves a debit.
- **Readers** follow the facts on their own. A check compares the ids the ledger published with the ids each reader applied.

## How a large change is validated

Each large step toward the target is checked before it stays. A large change, which is a new feature that a user or an operator sees as a whole, a new service or component, or a change of what a Target Architecture section describes, goes through three steps, decided in [0155](../decisions/archive/0.20.0/0155-a-large-feature-or-a-change-of-the-architecture-is-validated-in-three-steps-and-the-owner-confirms-it-before-the-merge.md):

- **1. Built as meant**: it does what its issue asked, shown by its tests and a run.
- **2. Worth releasing**: it is measured against what it replaces or against the aim, and it is decided whether it goes out.
- **3. Dropped when not**: when it is not worth releasing, it is closed and another way is looked for. The issue records what was learned.

For a large change, keep the design in the issue body.

1. Before asking for design approval, draw the current and proposed architecture. Mark affected components, boundaries and the direction of calls or events. Show relevant failure, retry and recovery paths. Use a second diagram if the first becomes hard to read.
2. Have a reviewer trace each acceptance criterion through the diagram and compare it with the current code. After review, update the diagram in place and record the corrections or that no change was needed.
3. During planning, check the latest reviewed diagram against the requirements and assign each affected path to a task. Before implementation, developers check it against the code and planned tests. Resolve omissions before proceeding. If the design changes, update the diagram and review the affected paths again. Ask the owner to confirm any change to the approved scope.
4. Link the reviewed diagram in the PR. Check the implementation and test evidence against it. Update the current views and translations when the implemented architecture changes.

When the owner asks for a feature, the agent that builds it says whether it counts as a large change, and the owner corrects that when it is wrong. The owner confirms the design of a large change before its code is written. The pull request describes the three steps, and the owner reads them and confirms the merge. Without that confirmation it stays open.

## The five sections of a view

1. **Current Architecture**: what exists on the branch you read, with one diagram.
2. **Assessment**: each capability with its state and its evidence.
3. **Target Architecture**: the direction that is decided or proposed. Nothing here is built yet.
4. **Architecture Evolution**: the major changes by release, each with its decision record.
5. **Next Steps**: the changes that are planned, each with its issue.

## The states of an assessment

| State | Meaning |
| --- | --- |
| Not Implemented | The capability is absent and no issue plans it. |
| Planned | A decision or an issue exists, and nothing is built. |
| Partial | A part is built. The row says which. |
| Implemented | It is built. No named test or measurement is cited for it here. |
| Verified | A named test, measurement or check supports the claim, within the scope the row states. |

Verified says nothing beyond its scope. A test on one instance on a laptop does not show what a cluster does, and nothing here says that JayPay is ready for real money: the bank is a stand-in inside banking-service, see [limitations](../limitations.md).

## Keeping the views current

- A pull request that changes what a view describes changes that view and its two translations in the same pull request. The pull request template asks which views are affected.
- `make verify STEPS=docs` fails when a view, a section or a translation is missing and when a link inside this folder leads nowhere.
- A release tag is the snapshot of the views of that release. Nothing is copied.
- Architecture Evolution starts at 0.10.0, the first release of the Rust services, and names only what a decision record or the changelog shows.

## Related

- [Decision records](../decisions/README.md): why each choice was made.
- [Changelog](../../CHANGELOG.md): what each release changed.
- [Retrospectives](../retrospectives/README.md): what went wrong and what changed after it.
