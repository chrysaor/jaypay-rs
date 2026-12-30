"""Only the disposable fixture broker opens a database connection or chooses its login."""

import json
import subprocess
from uuid import UUID

from runtime_intake_replay import literal
from runtime_inventory import require
from runtime_notice_recovery import docker


def session(container, database, role, sql):
    require(role in ("adapter", "reviewer", "publisher", "outsider"))
    return docker("exec", "-i", container, "psql", "-XqAt", "-v", "ON_ERROR_STOP=1",
                  "-h", "/tmp", "-U", role, "-d", database, stdin=sql, stderr=subprocess.PIPE)


class Broker:
    """The harness binds the database incarnation outside the restorable data."""

    def __init__(self, container, database, active, reader, publisher, adapter=None):
        self.container = container
        self.database = database
        self.active = active
        self._reader = reader
        self._publisher = publisher
        self._adapter = adapter

    def _call(self, role, sql):
        try:
            active = self.active()
        except OSError:
            return ""
        if self.database != active:
            return ""
        return session(self.container, self.database, role, sql)

    def read(self, principal, scope, batch, offset=0):
        if principal is None or principal is not self._reader:
            return None
        if not all(isinstance(v, str) and v.isascii() and v.isalnum() for v in (scope, batch)):
            return None
        if type(offset) is not int or not 0 <= offset < 2 ** 31:
            return None
        try:
            result = self._call("reviewer", f"SELECT read_reports('{scope}','{batch}',{offset},100)")
        except (subprocess.SubprocessError, OSError):
            return None
        return json.loads(result) if result else None

    def record(self, principal, records, snapshot, now):
        if principal is None or principal is not self._adapter:
            return None
        batch = snapshot["batch"]
        require(batch.isascii() and batch.isalnum())
        try:
            return self._call("adapter", f"SELECT record_inventory('{batch}',{literal(records)},"
                              f"{literal(snapshot)},'{now.isoformat()}')")
        except subprocess.CalledProcessError as error:
            if "permission denied for function record_inventory" not in error.stderr:
                raise
            return self._call("adapter", f"SELECT inventory_denied('{batch}')")

    def reserve(self, principal, batch):
        if principal is None or principal is not self._publisher:
            return None
        require(batch.isascii() and batch.isalnum())
        result = self._call("publisher", f"SELECT reserve_inventory('{batch}')")
        return json.loads(result) if result else None

    def dispatch(self, principal, attempt):
        if principal is None or principal is not self._publisher:
            return False
        return self._call("publisher", f"SELECT dispatch_inventory('{UUID(attempt)}')") == "t"
