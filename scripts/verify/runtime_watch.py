"""Single-reader watch rehearsal. The caller supplies the transport and authorization check."""


def token(value):
    return (isinstance(value, str) and bool(value.strip()) and "\x00" not in value
            and len(value.encode("utf-8")) <= 512)


class Stream:
    def __init__(self, store, granted, close):
        self.store = store
        self.granted = granted
        self.close = close
        self.closed = False
        try:
            self.generation, self.version = store.open()
        except Exception:
            close()
            raise
        self.check()

    def _end(self, reason):
        if not self.closed:
            self.closed = True
            try:
                if reason:
                    self.store.stop(self.generation, reason)
            finally:
                self.close()
        return False

    def disconnect(self):
        return self._end("disconnect")

    def check(self):
        if self.closed:
            return False
        try:
            if self.granted() is True:
                return True
        except Exception:
            pass
        return self._end("denied")

    def feed(self, event):
        if not self.check():
            return False
        parsed = self._parse(event)
        if isinstance(parsed, str):
            return self._end(parsed)
        version, observation = parsed
        try:
            accepted = self.store.advance(self.generation, self.version, version, observation)
        except Exception:
            self._end("disconnect")
            raise
        if accepted is not True:
            return self._end(None)
        self.version = version
        return True

    @staticmethod
    def _parse(event):
        try:
            kind = event["type"]
            obj = event["object"]
            if kind == "ERROR":
                code = obj["code"]
                reason = {410: "expired", 403: "denied"}.get(code) if type(code) is int else None
                return reason or "invalid"
            meta = obj["metadata"]
            version = meta["resourceVersion"]
            observation = None
            if kind != "BOOKMARK":
                uid = meta["uid"]
                if kind not in ("ADDED", "MODIFIED", "DELETED") or not token(uid):
                    return "invalid"
                observation = kind, uid
            if not token(version):
                return "invalid"
        except (KeyError, TypeError, UnicodeError):
            return "invalid"
        return version, observation
