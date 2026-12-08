# 0103. terraform-docs writes the inputs and outputs of each module

## Release

0.16.0 (unreleased)

## Status

accepted

## Context

[#408](https://github.com/chrysaor/jaypay-rs/issues/408) found that `infra/terraform/` had one `README.md` of 164 lines for seven modules.

- No module had a README of its own.
- None of the 45 variables had a `description`.
- Nothing told an agent what it may do in the folder.

A reader of a module had to read its code to learn its inputs.

## Options

Only one was recorded: a `README.md` in each module whose table of inputs and outputs `terraform-docs` writes from the code, with a gate that fails when a table differs from the code or a description is missing.

## Decision

- Every variable and every output of a module under `infra/terraform/modules` has a `description`.
- Each module has a `README.md`: what it creates, what it does not create, an example of its use, and the table of its inputs and outputs between the marks `BEGIN_TF_DOCS` and `END_TF_DOCS`. `make terraform-docs` writes the table from the code, as `infra/terraform/terraform-docs.yml` says.
- `make verify STEPS=terraform` fails for a variable or an output without a description and for a table that differs from the code. `make verify-selftest` plants one of each.
- `terraform-docs` runs from an image pinned by digest in `scripts/verify/verify.sh`, like the other tools of the gate.
- `infra/terraform/README.md` is the map: the tree, the checks, how the modules depend on each other, a link to each module, and what is common to an environment. What it said about one module moved into the README of that module.
- `infra/terraform/AGENTS.md` holds the rules for a change to a module.

## What we gave up

- The gate pulls one more image and runs it twice for each module.
- A change of a variable or an output needs `make terraform-docs` before the gate passes.
- The gate does not ask for a description of a variable or an output of `examples/`, and nothing checks the prose of a README against the code.

## When to decide again

When the modules get a second reader of their inputs and outputs, such as a registry, that needs another format than the table.

## Links

- [#408](https://github.com/chrysaor/jaypay-rs/issues/408)
