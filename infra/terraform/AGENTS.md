# Rules for an agent in infra/terraform

This folder holds modules and examples only. [README.md](README.md) is the map, and each module has a `README.md` of its own.

## What you may do

- Read every file.
- Run `make verify STEPS=terraform` from the repository root. It runs `fmt -check`, `init -backend=false`, `validate` and `test` from a pinned image, against a mocked provider, without credentials.
- Run `make terraform-docs` to write the table of inputs and outputs of each module again.
- Change a module, its tests, its `README.md` and the examples, through a pull request like any other change.

## What you may not do

- Do not run `terraform plan`, `apply`, `destroy` or `import` against an account. This repository has no account, no state and no backend that works: the bucket name in the examples is a placeholder.
- Do not look for credentials and do not ask a tool for them. A real environment lives in the private Terraform repository, and a person applies it there after reading the plan, see [ci-roles](modules/ci-roles/README.md).
- Do not write an account id, an address block of a real network, a domain of a real environment or a secret value. Use documentation values such as `203.0.113.0/24` and `example.net`.
- Do not edit the text between `BEGIN_TF_DOCS` and `END_TF_DOCS` by hand. Change the `description` in the code and run `make terraform-docs`.
- Do not write a comment in a `.tf` file. Names, descriptions and tests carry the meaning.

## When you change a module

1. Write the failing test in `modules/<module>/tests/` first, then the code that makes it pass.
2. Give every variable and every output a `description`: one sentence that says what the value is and where it is used, read from the code and not guessed.
3. Run `make terraform-docs` and commit the changed `README.md`.
4. Change the prose of the module's `README.md` when what it creates, what it does not create or its example changed. A fact of one module lives in that module's `README.md`, and the map only links to it.
5. Add a decision record to `docs/decisions/` when the change picks an option, adds or removes a resource of weight, or changes a rule, and a line to `CHANGELOG.md`.
6. Run `make verify STEPS=terraform`, and `make verify-selftest` when you changed a file it plants an error in.

A change of a module reaches an environment only when the Terraform repository names a release that holds it, see [Daily use](README.md#daily-use).

## Code Review Rules

### Loss of data

- A change that makes Terraform replace or destroy a database, a volume, a key, a bucket or a cluster is a finding unless the PR says so and how the data survives. Look for renamed resources and modules, a changed key of `for_each` and arguments that force a replacement. Safe path: a `moved` block for a new address.
- A default keeps data: deletion protection, a final snapshot and backups are turned off only by a variable whose description says what is lost.

### Access

- A policy names the actions and the resources it needs. Report `*` in an action, a resource or a principal, unless the statement is a `Deny`, a condition narrows it, AWS offers no narrower resource, or it is the resource of a key policy, where `*` means the key itself.
- A trust policy names who may take the role: the service account, or the repository with the branch or environment of the workflow. Report a wildcard that lets another repository, branch or pod take it.
- People and pipelines use roles with temporary credentials. Report an IAM user and an access key.
- Nothing is open to `0.0.0.0/0` except the public load balancer. A database and a node have no public address.

### Secrets and state

- The state holds every value Terraform reads or writes, and `sensitive` only hides it from the output. Report a secret value in a variable, a resource or a data source. Safe path: create the secret without its value, let AWS keep the password, or use an ephemeral value or a write-only argument.
- What stores data is encrypted at rest, and the state, the database and the secrets are reached over TLS only.

### Cost and use by others

- Say in the finding when a change adds a cost that runs by the hour, such as a NAT gateway, a load balancer, a larger node or a minimum capacity above 0, and the PR does not name it.
- Another repository uses these modules. Report a removed or renamed variable or output, a new variable without a default, and a default that changes what exists, when `CHANGELOG.md` does not tell the operator.
