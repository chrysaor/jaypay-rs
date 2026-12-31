import unittest
from copy import deepcopy

from runtime_coverage import verify_trace
from runtime_intake import revision
from runtime_shared import CHILD, CONFIG, PLATFORM, REPO


def sample():
    scope = dict(cluster="cluster", namespace="namespace", observer="observer", run="trial")
    plan = dict(scope=revision(scope), repo=REPO, child=CHILD, config=CONFIG, platform=PLATFORM, variant="v8")

    def instance(uid, digit, restart):
        return [uid, "regular", "app", "containerd://" + digit * 64, restart, REPO, CHILD, CONFIG, PLATFORM, "v8"]

    def event(kind, version, row, nonce=""):
        return dict(kind=kind, uid=row[0], version=version, instances=[row.copy()], nonce=nonce)

    marker = instance("marker", "a", 0)
    first = instance("brief", "b", 0)
    restarted = instance("brief", "c", 1)
    reference = [event("LIST", "rv-start", marker), event("ADDED", "rv-add", first),
                 event("MODIFIED", "rv-restart", restarted), event("DELETED", "rv-delete", restarted),
                 event("MODIFIED", "rv-end", marker, scope["run"])]
    return (scope, "rv-list", reference, deepcopy(reference), [marker, first, restarted],
            ["marker", "rv-end", scope["run"]], plan)


class Coverage(unittest.TestCase):
    def test_same_image_restart_and_deleted_pod_are_covered(self):
        self.assertIsNone(verify_trace(*sample()))

    def test_scope_and_marker_are_bound_to_this_run(self):
        for field in sample()[0]:
            with self.subTest(field=field), self.assertRaises(ValueError):
                args = sample()
                args[0][field] = "another"
                verify_trace(*args)
        for field in range(3):
            with self.subTest(marker=field), self.assertRaises(ValueError):
                args = sample()
                args[5][field] = "another"
                verify_trace(*args)

    def test_same_last_event_does_not_prove_continuity(self):
        for change in ("initial", "restart", "swap", "duplicate"):
            with self.subTest(change=change), self.assertRaises(ValueError):
                args = sample()
                observed = args[3]
                if change == "swap":
                    observed[1], observed[2] = observed[2], observed[1]
                elif change == "duplicate":
                    observed.insert(2, deepcopy(observed[2]))
                else:
                    observed.pop(0 if change == "initial" else 2)
                verify_trace(*args)

    def test_matching_watches_cannot_substitute_for_runtime_evidence(self):
        for index in range(3):
            with self.subTest(missing=index), self.assertRaises(ValueError):
                args = sample()
                args[4].pop(index)
                verify_trace(*args)
        args = sample()
        for trace in args[2:4]:
            del trace[1:4]
        with self.assertRaises(ValueError):
            verify_trace(*args)

    def test_matching_inputs_still_require_supported_instances_and_planned_images(self):
        for index, value in ((1, "unsupported"), (4, True), (5, "elsewhere"), (6, CONFIG),
                             (7, CHILD), (8, "linux/amd64"), (9, "v9")):
            with self.subTest(index=index), self.assertRaises(ValueError):
                args = sample()
                args[4][1][index] = value
                for trace in args[2:4]:
                    trace[1]["instances"][0][index] = value
                verify_trace(*args)

    def test_terminal_marker_must_be_a_modification_at_the_boundary(self):
        for change in ("kind", "later", "nonce"):
            with self.subTest(change=change), self.assertRaises(ValueError):
                args = sample()
                for trace in args[2:4]:
                    if change == "kind":
                        trace[-1]["kind"] = "DELETED"
                    elif change == "later":
                        trace.append(dict(trace[0], kind="MODIFIED", version="rv-after"))
                    else:
                        trace[-1]["nonce"] = "old"
                verify_trace(*args)

    def test_restarts_cannot_skip_an_instance_or_reuse_its_id(self):
        for index, value in ((4, 2), (3, "containerd://" + "b" * 64)):
            with self.subTest(index=index), self.assertRaises(ValueError):
                args = sample()
                args[4][2][index] = value
                for trace in args[2:4]:
                    for event in trace[2:4]:
                        event["instances"][0][index] = value
                verify_trace(*args)

    def test_duplicate_version_on_same_pod_is_not_a_new_event(self):
        args = sample()
        for trace in args[2:4]:
            trace[2]["version"] = trace[1]["version"]
        with self.assertRaises(ValueError):
            verify_trace(*args)

    def test_initial_inventory_is_sorted_and_not_empty(self):
        for change in ("absent", "unsorted"):
            with self.subTest(change=change), self.assertRaises(ValueError):
                args = sample()
                for trace in args[2:4]:
                    if change == "absent":
                        trace.pop(0)
                    else:
                        trace[1]["kind"] = "LIST"
                verify_trace(*args)

    def test_matching_watches_reject_events_outside_the_pod_lifetime(self):
        for change in ("before", "after", "repeat"):
            with self.subTest(change=change), self.assertRaises(ValueError):
                args = sample()
                for trace in args[2:4]:
                    if change == "before":
                        trace[1]["kind"] = "MODIFIED"
                    elif change == "after":
                        trace.insert(4, dict(trace[2], version="rv-late"))
                    else:
                        trace.insert(4, dict(trace[1], version="rv-reused"))
                verify_trace(*args)

    def test_ledger_may_not_repeat_an_instance_or_reassign_it_to_another_pod(self):
        for change in ("repeat", "reassign"):
            with self.subTest(change=change), self.assertRaises(ValueError):
                args = sample()
                if change == "repeat":
                    args[4].append(args[4][-1].copy())
                else:
                    args[4][1][0] = "marker"
                verify_trace(*args)

    def test_runtime_ids_must_be_valid_and_unique_across_formats(self):
        for identity in ("garbage", "b" * 64):
            with self.subTest(identity=identity), self.assertRaises(ValueError):
                args = sample()
                args[4][2][3] = identity
                for trace in args[2:4]:
                    for event in trace[2:4]:
                        event["instances"][0][3] = identity
                verify_trace(*args)
