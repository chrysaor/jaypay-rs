from collections import Counter
from enum import Enum
from itertools import permutations, product


class Fact(Enum):
    MOVED = "the bank proved a movement"
    FENCED = "no movement, and the last key can never be carried out"
    TIMEOUT = "no answer in time"
    NOT_FOUND = "an inquiry found no transfer"
    CLOSED = "closed by a staff member only"
    ACK = "received only"
    REFUSED = "refused without a promise of no movement"
    BAD = "identity, amount, currency or evidence disagree"
    RETURN = "the bank returned the money later"
    TWICE = "two movements confirmed"


CONDITIONS = ("issued", "ledger_ready", "gate_open", "remaining_limit", "binding_ok", "successor_approved", "positive")


def decide(facts, *, issued, ledger_ready, gate_open, remaining_limit, binding_ok, successor_approved, positive):
    if Fact.BAD in facts or Fact.TWICE in facts or (facts and not issued):
        return "CASE"
    if Fact.MOVED in facts and Fact.FENCED in facts:
        return "CASE"
    if Fact.RETURN in facts:
        return "RETURN_CASE" if Fact.MOVED in facts else "CASE"
    if Fact.MOVED in facts:
        return "CONFIRM_EVIDENCE"
    if issued and Fact.FENCED not in facts:
        return "INQUIRE_ONLY"
    if not (binding_ok and ledger_ready):
        return "HOLD"
    if not positive:
        return "CASE" if issued else "NO_BANK"
    if not (gate_open and remaining_limit):
        return "HOLD"
    if not issued:
        return "FIRST"
    return "NEXT" if successor_approved else "HOLD"


def require(holds, what):
    if not holds:
        raise SystemExit(f"dispatch policy: {what}")


def check():
    counts = Counter()
    for flags in product((False, True), repeat=len(Fact)):
        facts = frozenset(fact for fact, on in zip(Fact, flags) if on)
        for bits in product((False, True), repeat=len(CONDITIONS)):
            conditions = dict(zip(CONDITIONS, bits))
            action = decide(facts, **conditions)
            counts[action] += 1
            issued, ledger_ready, gate_open, remaining_limit, binding_ok, successor_approved, positive = bits
            after_a_fence = (
                issued
                and Fact.FENCED in facts
                and successor_approved
                and not facts & {Fact.MOVED, Fact.BAD, Fact.RETURN, Fact.TWICE}
            )
            first = not issued and not facts
            permitted = ledger_ready and gate_open and remaining_limit and binding_ok and positive and (first or after_a_fence)
            require((action in ("FIRST", "NEXT")) == bool(permitted), f"{sorted(f.name for f in facts)} {conditions} answers {action}")
            require(not (action == "FIRST" and issued), "FIRST after a key was issued")
            require(not (action == "NEXT" and not issued), "NEXT before a key was issued")
            if facts & {Fact.MOVED, Fact.RETURN, Fact.TWICE}:
                require(action in ("CASE", "RETURN_CASE", "CONFIRM_EVIDENCE"), f"a movement answers {action}")
            if issued and Fact.FENCED not in facts and Fact.MOVED not in facts:
                require(action in ("INQUIRE_ONLY", "CASE"), f"an unresolved key answers {action}")
    require(sum(counts.values()) == 2 ** (len(CONDITIONS) + len(Fact)), "not every input was decided")
    require(all(counts[action] for action in ("FIRST", "NEXT", "INQUIRE_ONLY")), "an action is unreachable")
    orders = 0
    for order in permutations((Fact.TIMEOUT, Fact.CLOSED, Fact.NOT_FOUND, Fact.MOVED, Fact.REFUSED, Fact.ACK)):
        facts = set()
        for fact in order + order:
            facts.add(fact)
            action = decide(facts, **dict.fromkeys(CONDITIONS, True))
            require(action == ("CONFIRM_EVIDENCE" if Fact.MOVED in facts else "INQUIRE_ONLY"), f"{[f.name for f in order]} answers {action}")
        orders += 1
    print(f"dispatch policy: {sum(counts.values())} inputs and {orders} orders of six facts decided as expected")


if __name__ == "__main__":
    check()
