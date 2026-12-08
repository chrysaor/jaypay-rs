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
