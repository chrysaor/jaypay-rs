# A self-test failure was reported as a pass

## What happened

[#147](https://github.com/chrysaor/jaypay-rs/pull/147) gave the containers of `compose.yaml` the label `jaypay.logs: component`. `make verify-selftest` failed on it, on the developer machine and in CI: the case that plants an unused variable on frontend-web planted nothing, so the `env` step passed where it had to fail. The PR was opened with the statement that the self-test passed. CI failed and the merge did not happen. Nothing reached `develop`.

## Cause

Two things.

- The case edited `compose.yaml` with a pattern that expected `image:` on the line right after `frontend-web:`. The label came between them, and the edit changed nothing.
- The developer ran the checks through a wrapper script that wrote `echo "$(date +%H:%M:%S) selftest exit=$?"`. The shell runs `date` before it expands `$?`, so the line always said `exit=0`. Only that line was read, not the output of the self-test, which ended with `1 self-test case(s) failed`.

## Fix

The pattern allows any lines of the container before `image:`, as the other cases of the file already do.

## Why the checks missed it

They did not. The self-test failed as it should, and CI stopped the merge. What failed was the reading of the local run.

## What changed so it is caught next time

- The wrapper stores the exit code in a variable on the line after the command and exits with it.
- A run counts as passed on the line the tool prints, `PASSED: <steps>` of `make verify` and `verify.sh catches every planted failure` of the self-test, not on a line a wrapper wrote.
