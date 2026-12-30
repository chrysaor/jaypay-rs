"""Synthetic schedule and simulated delivery only. The fixture owns time and batch identity."""

from dataclasses import dataclass
from datetime import datetime
import json

from runtime_intake_replay import literal
from runtime_inventory import require


@dataclass(frozen=True)
class Slot:
    batch: str
    context: dict
    expected: dict
    start: datetime
    deadline: datetime

    def __post_init__(self):
        require(self.batch.isascii() and self.batch.isalnum() and self.start < self.deadline)

    def register(self, db):
        return db(f"SELECT health_open('{self.batch}',{literal(self.context)},{literal(self.expected)},"
                  f"'{self.start.isoformat()}','{self.deadline.isoformat()}')")

    def submit(self, db, snapshot, now):
        source = snapshot["source"]
        require(source in ("daily", "runtime"))
        require(self.register(db) == "t")
        return db(f"SELECT health_ingest('{self.batch}','{source}',{literal(snapshot)},'{now.isoformat()}')")


def observe(schedule, now, heartbeat, rows):
    problems = set()
    if heartbeat != now:
        problems.add("silent")
    if rows is None:
        return problems | {"storage"}
    for slot in schedule:
        if slot.start > now:
            continue
        state, delivered = rows.get(slot.batch, (None, False))
        if state == "held" and not delivered:
            problems.add("pending")
        if slot.deadline <= now and state not in ("held", "sealed"):
            problems.add("missing_slot")
    return problems


def dispositions(db):
    return json.loads(db("""
        SELECT coalesce(jsonb_object_agg(batch, jsonb_build_array(state,
            EXISTS (SELECT FROM attempts WHERE category='health' AND provider='github' AND state='confirmed')
            AND EXISTS (SELECT FROM attempts a WHERE a.batch=i.batch AND category='health'
                        AND provider='discord' AND a.state='confirmed'))), '{}')
        FROM intakes i
    """))


def payload():
    return dict(title="Image scan incomplete", batches=1, link="https://private.invalid/scan-health",
                allowed_mentions=dict(parse=[]))


def reserve(db, slot):
    row = db(f"SELECT reserve_health('{slot.batch}',{literal(payload())})")
    return json.loads(row) if row else None


def deliver(db, provider, attempt, configured=True):
    if not attempt or not configured:
        return False
    require(attempt["message"] == payload())
    if db(f"SELECT dispatch(1,'{attempt['id']}')") != "t":
        return False
    receipt = provider.publish(attempt)
    return bool(receipt and provider.confirm(db, 1, attempt["id"], attempt["destination"], receipt))


def sweep(db, provider, schedule, now, configured=True):
    for slot in schedule:
        if now < slot.start:
            continue
        slot.register(db)
        state = db(f"SELECT health_tick('{slot.batch}','{now.isoformat()}')")
        require(state in ("collecting", "sealed", "held"))
        if state == "held":
            attempt = reserve(db, slot)
            if deliver(db, provider, attempt, configured) and attempt["destination"] == "repo":
                deliver(db, provider, reserve(db, slot), configured)
    return now
