# The Collector check failed on a time layout that two log formats shared

## What happened

`make verify` failed in the `charts` step on a branch that only added a test to money-service. `scripts/check-collector-logs.py` reported that the Collector could not parse the time of one pod log line:

```
"operator_id": "pod-log", "operator_type": "container",
"error": "failed to parse time: parsing time \"2026-11-30T18:44:13.807792360Z\": extra text: \"Z\""
```

The line was a valid CRI line, and the check writes the same bytes on every run. The step passed three times in a row when it ran again, and the check alone passed 25 times in a row after that.

## Cause

The cluster part of the check wrote the pod logs of `dev` in the Docker JSON format and those of `local` in the CRI format, and one Collector read both with one `container` operator.

In the Collector 0.165.0 the operator keeps the time layout in a field, `p.timeLayout` in `pkg/stanza/operator/parser/container/parser.go`. It sets the field for every entry, `goTimeLayout` for a Docker line and `criTimeLayout` for a CRI line, and reads it right after, without a lock. `pkg/stanza/fileconsumer/file.go` reads each file in its own goroutine, so entries of a Docker file and of a CRI file pass through the operator at the same time.

A Go string is a pointer and a length, and writing one is two writes. A goroutine that reads the field while two others write it can get the pointer of `criTimeLayout`, 35 bytes, with the length of `goTimeLayout`, 24 bytes. The first 24 bytes of `criTimeLayout` are `2006-01-02T15:04:05.9999`. That layout reads the whole fraction and leaves the `Z`, which is the error above. Either whole layout parses the line: `goTimeLayout` takes any number of fraction digits and then the `Z`.

This was not reproduced on purpose. Six runs with 300 files of mixed formats and one run with 144000 lines gave no error. The cause above is what the source allows and the only layout found that gives this error text for this line. The failed run happened while two other builds used the machine, which makes a goroutine more likely to be stopped between the two writes.

A node has one container runtime, so the Collector of a running cluster writes the same layout to the field every time and cannot read a mixed one. Only the check gave one operator both formats.

## Why the checks missed it

The check passed on every run since [#150](https://github.com/chrysaor/jaypay-rs/issues/150) changed it last. The two formats were not there to test both: the files of `local` and `dev` need different content, because the Collector tells files apart by their first bytes and skips a file whose first bytes it already saw. Writing one environment in another format made them differ, and brought two formats into one operator as a side effect that nothing named.

## Fix

[#252](https://github.com/chrysaor/jaypay-rs/issues/252) runs the cluster part twice, once with every pod log in the CRI format and once with every one in the Docker JSON format. The files of the two environments differ by their times instead. One Collector run now reads one format, as a node does, and both formats are still checked.

## What changed so it is caught next time

- The check names the run in its output, `cluster with containerd` and `cluster with Docker`, so a failure says which format it read.
- With the same times in both environments the check fails with 90 missing records, which shows that it notices a file the Collector skipped.
- The race in the Collector is still there for anyone who gives one `container` operator two formats. It is not reported upstream yet.
