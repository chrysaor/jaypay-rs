from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
import unittest
from unittest.mock import Mock, call

from runtime_watch import Stream


def pod(kind="ADDED", version="rv-A", uid="pod"):
    return {"type": kind, "object": {"metadata": {"resourceVersion": version, "uid": uid},
                                    "spec": {"private": "PRIVATE-CANARY"}}}


class Watch(unittest.TestCase):
    def start(self):
        self.store = Mock()
        self.store.open.return_value = (7, "rv-Z")
        self.store.advance.return_value = True
        self.granted = Mock(return_value=True)
        self.close = Mock()
        self.stream = Stream(self.store, self.granted, self.close)

    def stopped(self, reason):
        self.granted.side_effect = None
        self.granted.return_value = True
        self.assertIs(self.stream.feed(pod()), False)
        self.stream.disconnect()
        self.close.assert_called_once_with()
        self.store.stop.assert_called_once_with(7, reason)

    def test_opaque_checkpoint_and_minimal_observations(self):
        self.start()
        out = StringIO()
        with redirect_stdout(out), redirect_stderr(out):
            for event in (pod(), pod("MODIFIED", "9"), pod("DELETED", "10"),
                          {"type": "BOOKMARK", "object": {"metadata": {"resourceVersion": "2"}}}):
                self.assertIs(self.stream.feed(event), True)
            self.stream.disconnect()
            self.stopped("disconnect")
        self.assertNotIn("PRIVATE-CANARY", out.getvalue())
        self.assertEqual(self.store.mock_calls, [
            call.open(), call.advance(7, "rv-Z", "rv-A", ("ADDED", "pod")),
            call.advance(7, "rv-A", "9", ("MODIFIED", "pod")),
            call.advance(7, "9", "10", ("DELETED", "pod")),
            call.advance(7, "10", "2", None), call.stop(7, "disconnect")])

    def test_recheck_permission_on_open_connection(self):
        for decision in (False, None, 1, "true", RuntimeError("PRIVATE-CANARY")):
            with self.subTest(decision=type(decision)):
                self.start()
                self.assertIs(self.stream.feed(pod()), True)
                self.granted.side_effect = [decision]
                out = StringIO()
                with redirect_stdout(out), redirect_stderr(out):
                    self.assertIs(self.stream.feed(pod("DELETED", "rv-B")), False)
                self.assertNotIn("PRIVATE-CANARY", out.getvalue())
                self.stopped("denied")
                self.store.advance.assert_called_once_with(7, "rv-Z", "rv-A", ("ADDED", "pod"))

    def test_error_and_invalid_events_never_advance(self):
        cases = [(None, "invalid"), ({}, "invalid"), (pod("OTHER"), "invalid"),
                 (pod(uid=""), "invalid"), (pod(uid=1), "invalid"),
                 (pod(version=""), "invalid"), (pod(version=1), "invalid"),
                 ({"type": "BOOKMARK", "object": {}}, "invalid")]
        for code, reason in ((410, "expired"), (403, "denied"), ("410", "invalid")):
            cases.append(({"type": "ERROR", "object": {"code": code}}, reason))
        for event, reason in cases:
            with self.subTest(event=event):
                self.start()
                self.assertIs(self.stream.feed(event), False)
                self.stopped(reason)
                self.store.advance.assert_not_called()

    def test_stale_generation_cannot_stop_the_successor(self):
        self.start()
        self.store.advance.return_value = False
        self.assertIs(self.stream.feed(pod()), False)
        self.assertIs(self.stream.feed(pod()), False)
        self.stream.disconnect()
        self.store.advance.assert_called_once_with(7, "rv-Z", "rv-A", ("ADDED", "pod"))
        self.store.stop.assert_not_called()
        self.close.assert_called_once_with()

    def test_takeover_after_commit_before_disconnect(self):
        self.start()
        self.assertIs(self.stream.feed(pod()), True)
        self.store.open.return_value = (8, "rv-A")
        successor_close = Mock()
        successor = Stream(self.store, self.granted, successor_close)
        self.store.advance.side_effect = [False, True]
        event = pod("DELETED", "rv-B")
        self.assertIs(self.stream.feed(event), False)
        self.assertIs(successor.feed(event), True)
        self.stream.disconnect()
        self.close.assert_called_once_with()
        successor_close.assert_not_called()
        self.store.stop.assert_not_called()
        self.assertEqual(self.store.advance.call_args_list, [
            call(7, "rv-Z", "rv-A", ("ADDED", "pod")),
            call(7, "rv-A", "rv-B", ("DELETED", "pod")),
            call(8, "rv-A", "rv-B", ("DELETED", "pod"))])

    def test_idle_connection_closes_on_permission_loss(self):
        self.start()
        self.assertIs(self.stream.check(), True)
        self.granted.return_value = False
        self.assertIs(self.stream.check(), False)
        self.stopped("denied")
        self.store.advance.assert_not_called()

    def test_storage_failure_always_closes_once(self):
        for operation in ("open", "advance", "stop"):
            with self.subTest(operation=operation):
                store, close = Mock(), Mock()
                store.open.return_value = (7, "rv-Z")
                getattr(store, operation).side_effect = OSError("storage unavailable")
                with self.assertRaises(OSError):
                    stream = Stream(store, lambda: True, close)
                    if operation == "stop":
                        stream.disconnect()
                    else:
                        stream.feed(pod())
                if operation != "open":
                    self.assertIs(stream.feed(pod()), False)
                    stream.disconnect()
                    store.stop.assert_called_once_with(7, "disconnect")
                self.assertEqual(store.advance.call_count, int(operation == "advance"))
                close.assert_called_once_with()

    def test_expired_checkpoint_storage_error_reaches_caller(self):
        self.start()
        self.store.stop.side_effect = TypeError("storage unavailable")
        with self.assertRaises(TypeError):
            self.stream.feed({"type": "ERROR", "object": {"code": 410}})
        self.stopped("expired")
        self.store.advance.assert_not_called()
