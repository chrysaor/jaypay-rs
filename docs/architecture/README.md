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
