"""Bounded state exploration for verification/cleanup_recovery.tla.

Models two conflicting clients, plan cancellation, fresh plan issuance,
(volume_serial, file_index) identity rotation, durable intent/receipt claims,
and crash/restart at every volatile boundary.
"""
from collections import deque
from dataclasses import dataclass, replace

MAX_IDENTITY_EPOCH = 2
MAX_PLAN_SEQ = 3
MAX_CRASHES = 1


@dataclass(frozen=True)
class State:
    live: int = 3                      # bitmask of live targets (0b11 = both live)
    id_epoch: tuple = (1, 1)           # abstract (volume_serial, file_index) epoch per target
    checked: int = 0                   # volatile survivor recheck mask
    plan_seq: int = 0                  # monotonic issued plan counter
    plan_id: tuple = (0, 0)            # active plan id per client (0 = none/cancelled)
    plan_epoch: tuple = (0, 0)         # identity epoch captured when plan was issued
    claimed: int = 0                   # durable intent mask
    receipt: int = 0                   # durable completion receipt mask
    effects: tuple = (0, 0)            # recycle effects applied per target
    crashes: int = 0                   # crash/restart transitions taken


def _set_tuple(t, idx, val):
    lst = list(t)
    lst[idx] = val
    return tuple(lst)


def steps(s: State, serialized: bool):
    lock_free = s.checked == 0 and (s.claimed & ~s.receipt) == 0

    for i in range(2):
        bit, other = 1 << i, 1 << (1 - i)
        # Durable completion receipt
        if s.claimed & bit:
            if s.receipt & bit:
                continue  # completed operations are never retried
            if s.effects[i]:
                yield (
                    f"{i} persist outcome",
                    replace(
                        s,
                        receipt=s.receipt | bit,
                        plan_id=_set_tuple(s.plan_id, i, 0),
                        plan_epoch=_set_tuple(s.plan_epoch, i, 0),
                    ),
                )
            elif (
                (s.checked & bit)
                and s.plan_id[i] != 0
                and s.plan_epoch[i] == s.id_epoch[i]
            ):
                yield (
                    f"{i} recycle",
                    replace(
                        s,
                        live=s.live & ~bit,
                        effects=_set_tuple(s.effects, i, s.effects[i] + 1),
                    ),
                )
            # An unresolved claim after crash requires independent reconciliation.
            continue

        # Fresh plan issuance
        if (s.live & bit) and (s.live & other) and s.plan_id[i] == 0 and s.plan_seq < MAX_PLAN_SEQ:
            next_seq = s.plan_seq + 1
            yield (
                f"{i} issue plan#{next_seq}",
                replace(
                    s,
                    plan_seq=next_seq,
                    plan_id=_set_tuple(s.plan_id, i, next_seq),
                    plan_epoch=_set_tuple(s.plan_epoch, i, s.id_epoch[i]),
                ),
            )

        # Plan cancellation (before durable claim)
        if s.plan_id[i] != 0:
            yield (
                f"{i} cancel plan#{s.plan_id[i]}",
                replace(
                    s,
                    plan_id=_set_tuple(s.plan_id, i, 0),
                    plan_epoch=_set_tuple(s.plan_epoch, i, 0),
                    checked=s.checked & ~bit,
                ),
            )

        # (volume_serial, file_index) identity rotation
        if (s.live & bit) and s.id_epoch[i] < MAX_IDENTITY_EPOCH:
            yield (
                f"{i} rotate identity",
                replace(s, id_epoch=_set_tuple(s.id_epoch, i, s.id_epoch[i] + 1)),
            )

        # Survivor recheck requires matching identity epoch and (when serialized) lock
        if (
            (s.live & bit)
            and (s.live & other)
            and not (s.checked & bit)
            and s.plan_id[i] != 0
            and s.plan_epoch[i] == s.id_epoch[i]
            and (not serialized or lock_free)
        ):
            yield f"{i} recheck survivor", replace(s, checked=s.checked | bit)

        # Record durable intent before recycle
        if (s.checked & bit) and s.plan_id[i] != 0 and s.plan_epoch[i] == s.id_epoch[i]:
            yield f"{i} record intent", replace(s, claimed=s.claimed | bit)

    # Crash and restart drops volatile checks and unclaimed plans
    unclaimed_plan = any(
        s.plan_id[i] != 0 and not (s.claimed & (1 << i)) for i in range(2)
    )
    if s.crashes < MAX_CRASHES and (s.checked != 0 or unclaimed_plan):
        next_plan_id = tuple(
            s.plan_id[i] if (s.claimed & (1 << i)) else 0 for i in range(2)
        )
        next_plan_epoch = tuple(
            s.plan_epoch[i] if (s.claimed & (1 << i)) else 0 for i in range(2)
        )
        yield (
            "crash and restart",
            replace(
                s,
                checked=0,
                plan_id=next_plan_id,
                plan_epoch=next_plan_epoch,
                crashes=s.crashes + 1,
            ),
        )


def explore(serialized: bool):
    q = deque([(State(), [])])
    visited = set()
    stale_blocked = False
    while q:
        s, trace = q.popleft()
        if s in visited:
            continue
        visited.add(s)
        if s.live == 0 or max(s.effects) > 1 or (s.receipt & s.live):
            return trace, visited, stale_blocked
        for i in range(2):
            if s.plan_id[i] != 0 and s.plan_epoch[i] < s.id_epoch[i]:
                stale_blocked = True
        for event, target in steps(s, serialized):
            q.append((target, trace + [event]))
    return None, visited, stale_blocked


if __name__ == "__main__":
    witness, _, _ = explore(False)
    assert witness, "missing counterexample for the unlocked variant"
    failure, checked, stale_blocked = explore(True)
    assert not failure, f"safety violation: {failure}"
    assert any(s.receipt == 1 for s in checked) and any(s.receipt == 2 for s in checked)
    assert any(s.crashes > 0 for s in checked), "crash/restart branch was not explored"
    assert any(max(s.id_epoch) > 1 for s in checked), "identity rotation branch was not explored"
    assert any(s.plan_seq >= 2 for s in checked), "plan re-issuance branch was not explored"
    assert stale_blocked, "stale plan after identity rotation was not encountered"
    print("Unsafe variant:", " -> ".join(witness))
    print(
        f"Checked {len(checked)} states "
        f"(MaxIdentityEpoch={MAX_IDENTITY_EPOCH}, MaxPlanSeq={MAX_PLAN_SEQ}, MaxCrashes={MAX_CRASHES}): "
        "survivor >= 1, effects <= 1, stale plans blocked, crashes reconciled"
    )
