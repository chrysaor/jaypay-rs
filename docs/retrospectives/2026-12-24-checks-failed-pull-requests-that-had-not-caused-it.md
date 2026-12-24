# Two checks failed pull requests that had not caused it

## What happened

On 2026-12-24 the charts step failed three runs of CI because a schema of Kubernetes was not downloaded, [#951](https://github.com/chrysaor/jaypay-rs/issues/951). Then the pull request that fixed it failed on the Kafka test of event-flow-service, [#956](https://github.com/chrysaor/jaypay-rs/issues/956), which it does not touch.

## Cause

Both checks took something outside of the code to be ready. The charts step downloaded every schema again at each run and gave up at the first one it could not get. The Kafka test published its first step as soon as Kafka said it had started. The topic did not exist yet, and `FlowEvents` drops a step that Kafka does not take within 2 seconds, so the test waited for a step that was gone.

## Fix

The charts step keeps the schemas and asks again only for the missing ones. The tests that publish flow steps to a real Kafka make the topic and wait until each of its partitions answers.

## Why the checks missed it

On a fast runner both work. The two tests of the flow steps in `backend/libs/common` had the same gap and had not failed.

## What changed so it is caught next time

[`create_topic`](../../backend/libs/common/tests/support/topic.rs) returns only once the topic can be used, and every test that makes a topic shares it. With the limit of 2 seconds lowered to 60 milliseconds for a trial, the test failed as it did in CI without it, and passed with it.
