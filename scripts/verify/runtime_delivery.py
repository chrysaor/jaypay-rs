from itertools import count
from threading import Lock

from runtime_inventory import INVALID
from runtime_reports import policy_entries, report_evidence


class Book:
    def __init__(self):
        self._lock = Lock()
        self._batches = {}
        self._held = set()
        self._attempts = count(1)
        self._pending = {}
        self._confirmed = set()

    def plan(self, batch, data, now, policy_text, version):
        if not isinstance(batch, str) or not batch or batch.strip() != batch:
            return False
        try:
            summary, findings = report_evidence(data, now, policy_entries(policy_text, now.date()), version)
        except INVALID:
            summary = dict(complete=False)
        with self._lock:
            if not summary["complete"]:
                if batch in self._batches:
                    self._held.add(batch)
                return False
            if self._batches.setdefault(batch, findings) != findings:
                self._held.add(batch)
            return batch not in self._held

    def claim(self, batch, category, worker):
        if not isinstance(batch, str) or worker not in ("daily", "runtime"):
            return None
        with self._lock:
            if batch in self._held or not any(f[0] == category for f in self._batches.get(batch, ())):
                return None
            issue = (category, None)
            key = (category, batch) if issue in self._confirmed else issue
            if key in self._confirmed or key in self._pending.values():
                return None
            attempt = next(self._attempts)
            self._pending[attempt] = key
            return attempt

    def confirm(self, attempt):
        with self._lock:
            if type(attempt) is not int or attempt not in self._pending:
                return False
            self._confirmed.add(self._pending.pop(attempt))
            return True

    def release(self, attempt, *, absent, fenced):
        with self._lock:
            if type(attempt) is not int or absent is not True or fenced is not True:
                return False
            return self._pending.pop(attempt, None) is not None

    def counts(self):
        with self._lock:
            issues = sum(batch is None for _, batch in self._confirmed)
            blocked = {(target, advisory, package) for findings in self._batches.values()
                       for _, target, advisory, package, _ in findings}
            return dict(issues=issues, alerts=len(self._confirmed) - issues,
                        pending=len(self._pending), blocked=len(blocked))
