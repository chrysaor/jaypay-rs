# A success line could hide a failed background check

## What happened

While testing [#864](https://github.com/chrysaor/jaypay-rs/issues/864), we gave a background check a command that printed an earlier success and exited with status 1. The self-test printed the failure and still counted zero failures. We reproduced this with a fixture. We have no evidence that a real failed check passed in CI.

## Cause

The parent waited for the group and searched each log for any line starting with `ok `. The last lines of a failed command could include such a line. The child updated its own failure count, which the parent could not see.

## Fix

Each child starts with its own count and exits unsuccessfully if the result differs from the expectation. The parent waits for each process by ID and counts unsuccessful exits. It keeps the logs for diagnosis and waits before removing the temporary directories.

## Why the checks missed it

The planted cases checked what the gate rejected. They did not check how the parent handled a failed background case that printed an earlier success.

## What changed so it is caught next time

Every self-test share runs an isolated command that prints a success line and exits with status 1. The regression test requires the parent to count one failure.

## What an operator does with a cluster that ran the code

No cluster action is needed. If a previous self-test log contains a failure despite a green job, rerun the affected check with the corrected script.
