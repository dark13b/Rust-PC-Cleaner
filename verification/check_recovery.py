"""Bounded state exploration. Two conflicting clients, with crash/retry at every boundary."""
from collections import deque
from dataclasses import dataclass, replace


@dataclass(frozen=True)
class State:
    live: int = 3
    checked: int = 0
    claimed: int = 0
    receipt: int = 0
    effects: tuple = (0, 0)


def steps(s, serialized):
    for i in range(2):
        bit, other = 1 << i, 1 << (1 - i)
        if s.claimed & bit:
            if s.receipt & bit:
                continue  # completed operations are never retried
            if s.effects[i]:
                yield f"{i} persist outcome", replace(s, receipt=s.receipt | bit)
            elif s.checked & bit:
                counts = list(s.effects)
                counts[i] += 1
                yield f"{i} recycle", replace(s, live=s.live & ~bit, effects=tuple(counts))
            # An unresolved claim after a crash needs independent reconciliation.
        elif s.checked & bit:
            yield f"{i} record intent", replace(s, claimed=s.claimed | bit)
        elif (s.live & bit and s.live & other and
              (not serialized or not (s.checked | (s.claimed & ~s.receipt)))):
            yield f"{i} recheck survivor", replace(s, checked=s.checked | bit)
    if s.checked:
        yield "crash and restart", replace(s, checked=0)


def explore(serialized):
    q = deque([(State(), [])])
    visited = set()
    while q:
        s, trace = q.popleft()
        if s in visited:
            continue
        visited.add(s)
        if s.live == 0 or max(s.effects) > 1 or s.receipt & s.live:
            return trace, visited
        for event, target in steps(s, serialized):
            q.append((target, trace + [event]))
    return None, visited


if __name__ == "__main__":
    witness, _ = explore(False)
    assert witness, "missing counterexample for the unlocked variant"
    failure, checked = explore(True)
    assert not failure, failure
    assert any(s.receipt == 1 for s in checked) and any(s.receipt == 2 for s in checked)
    print("Unsafe variant:", " -> ".join(witness))
    print(f"Checked {len(checked)} states under serialization and persistent claims")
