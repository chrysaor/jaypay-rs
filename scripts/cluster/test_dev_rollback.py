import json
import unittest
from copy import deepcopy
from io import BytesIO, StringIO, TextIOWrapper
from unittest.mock import patch

from dev_rollback import judge, main
from test_dev_observer import capture


def rollback():
    replay = capture()
    forward = deepcopy(replay["expected"])
    forward["stage_started_at"] = 600
    replay["expected"]["stage"] = replay["observed"]["stage"] = "return-1"
    for record in replay["expected"], replay["observed"]["report"], replay["artifacts"]:
        record["baseline"], record["candidate"] = record["candidate"], record["baseline"]
    drain = dict(run_id=forward["run_id"], stage="return-1", source=deepcopy(forward["candidate"]),
                 target=deepcopy(forward["baseline"]), window_start=820, window_end=1000,
                 write_fenced=True, fenced_at=1001, checked_at=1002,
                 schema_compatible=True, writers=0, in_flight=0, unknown_bank=0, consumers=0,
                 outbox=0, financial_errors=0, reconciled=True)
    return dict(forward=forward, replay=replay, drain=drain)


class Rollback(unittest.TestCase):
    def setUp(self):
        self.data = rollback()

    def test_retry_preserves_evidence_but_does_not_extend_freshness(self):
        original = deepcopy(self.data)
        for now in (1002, 1002, 1060):
            self.assertEqual(judge(self.data, now), "PASS")
        self.assertEqual(judge(self.data, 1061), "HOLD")
        self.assertEqual(self.data, original)

    def test_unknown_work_missing_fence_or_unproven_compatibility_holds(self):
        for key in ("writers", "in_flight", "unknown_bank", "consumers", "outbox"):
            for value in (1, -1, False, 0.0, "0", None):
                with self.subTest(key=key, value=value):
                    self.assertEqual(judge(self.changed_drain(**{key: value}), 1002), "HOLD")
        for key in ("write_fenced", "reconciled", "schema_compatible"):
            for value in (False, 1, "true", None):
                with self.subTest(key=key, value=value):
                    self.assertEqual(judge(self.changed_drain(**{key: value}), 1002), "HOLD")
        for value in (-1, False, "0", 0.0):
            self.assertEqual(judge(self.changed_drain(financial_errors=value), 1002), "HOLD")

    def changed_drain(self, **changes):
        return self.data | {"drain": self.data["drain"] | changes}

    def test_drain_is_bound_to_the_run_return_stage_and_window(self):
        for change in (dict(run_id="different"), dict(stage="canary-1"), dict(window_start=819),
                       dict(window_end=1001), dict(window_end=1000.0), dict(fenced_at=999),
                       dict(checked_at=1000), dict(checked_at=1003), dict(checked_at=1001.5)):
            with self.subTest(change=change):
                self.assertEqual(judge(self.changed_drain(**change), 1002), "HOLD")
        self.assertEqual(judge(self.changed_drain(fenced_at=1000, checked_at=1000), 1002), "PASS")

    def test_source_and_target_must_reverse_the_original_plan(self):
        for side, role in (("source", "candidate"), ("target", "baseline")):
            for field in ("revision", "digest"):
                for envelope, key in (("drain", side), ("forward", role)):
                    with self.subTest(envelope=envelope, key=key, field=field):
                        data = deepcopy(self.data)
                        data[envelope][key][field] = "other" if field == "revision" else "sha256:" + "f" * 64
                        self.assertEqual(judge(data, 1002), "HOLD")
        data = deepcopy(self.data)
        data["replay"] = capture()
        data["replay"]["expected"]["stage"] = data["replay"]["observed"]["stage"] = "return-1"
        self.assertEqual(judge(data, 1002), "HOLD")

    def test_forward_plan_cannot_come_from_another_run_or_the_return_stage(self):
        for change in (dict(environment="prod"), dict(policy="other"), dict(run_id="other"),
                       dict(stage="return-1"), dict(stage=" "), dict(stage_started_at=820),
                       dict(stage_started_at=821), dict(stage_started_at=False)):
            with self.subTest(change=change):
                data = self.data | {"forward": self.data["forward"] | change}
                self.assertEqual(judge(data, 1002), "HOLD")

    def test_incomplete_or_ambiguous_records_hold(self):
        for fields in ((), ("forward",), ("drain",), ("replay",)):
            record = self.data[fields[0]] if fields else self.data
            for key in list(record) + ["extra"]:
                with self.subTest(fields=fields, key=key):
                    changed = record.copy()
                    if key == "extra":
                        changed[key] = True
                    else:
                        del changed[key]
                    data = self.data | {fields[0]: changed} if fields else changed
                    self.assertEqual(judge(data, 1002), "HOLD")

    def test_idle_return_target_or_missing_scrape_holds_despite_drain(self):
        for metric in ("up", "requests"):
            data = deepcopy(self.data)
            values = data["replay"][metric]["data"]["result"][0]["values"]
            if metric == "up":
                values.pop()
            else:
                for pair in values:
                    pair[1] = "500"
            self.assertEqual(judge(data, 1002), "HOLD")

    def test_confirmed_harm_stops_even_when_other_evidence_is_stale_or_absent(self):
        self.assertEqual(judge({"drain": {"financial_errors": 1}}, 1061), "STOP")
        for side in ("baseline", "candidate"):
            data = deepcopy(self.data)
            del data["drain"]
            data["replay"]["observed"]["report"][side]["financial_errors"] = 1
            self.assertEqual(judge(data, 1061), "STOP")

    def test_command_rejects_ambiguous_or_oversized_input_without_echoing_it(self):
        raw = json.dumps(self.data).encode()
        stop = json.dumps(self.changed_drain(financial_errors=1)).encode()
        limit = 4 * 1024 * 1024
        for payload, verdict, code in ((raw.ljust(limit), "PASS", 0), (stop, "STOP", 1),
                                       (raw.ljust(limit + 1), "HOLD", 2),
                                       (b'{"drain":"private",' + raw[1:], "HOLD", 2),
                                       (b'{"private":', "HOLD", 2), (b"\xff", "HOLD", 2)):
            with self.subTest(length=len(payload)), patch("sys.stdin", TextIOWrapper(BytesIO(payload))), \
                    patch("sys.stdout", new_callable=StringIO) as output, \
                    patch("sys.stderr", new_callable=StringIO) as errors, patch("time.time", return_value=1002):
                self.assertEqual(main(), code)
                self.assertEqual(output.getvalue(), f"Dev rollback rehearsal only: {verdict}\n")
                self.assertEqual(errors.getvalue(), "")
