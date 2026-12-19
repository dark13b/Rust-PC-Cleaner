---- MODULE cleanup_recovery ----
EXTENDS Naturals, FiniteSets, Sequences

CONSTANTS
  Serialized,        \* TRUE for locked/serialized ATLAS protocol, FALSE for unsafe control
  MaxIdentityEpoch,  \* Bound on (volume_serial, file_index) replacement epochs
  MaxPlanSeq,        \* Bound on plan issuance sequence numbers
  MaxCrashes         \* Bound on crash/restart transitions

Clients == {0, 1}
NoPlan == 0

VARIABLES
  live,         \* Subset of Clients whose target file is currently live on disk
  idEpoch,      \* [Clients -> 1..MaxIdentityEpoch] abstract (volume_serial, file_index) epoch
  checked,      \* Subset of Clients holding a live survivor recheck
  planSeq,      \* Next global plan id counter (1..MaxPlanSeq)
  planId,       \* [Clients -> 0..MaxPlanSeq] active plan id (0 = none/cancelled)
  planEpoch,    \* [Clients -> 0..MaxIdentityEpoch] identity captured at plan issuance
  claimed,      \* Subset of Clients with a durable intent record
  receipt,      \* Subset of Clients with a durable completion receipt
  effects,      \* [Clients -> Nat] count of recycle effects applied per target
  crashes       \* Number of crash/restart transitions taken

vars == <<live, idEpoch, checked, planSeq, planId, planEpoch, claimed, receipt, effects, crashes>>

TypeOK ==
  /\ live \subseteq Clients
  /\ idEpoch \in [Clients -> 1..MaxIdentityEpoch]
  /\ checked \subseteq Clients
  /\ planSeq \in 0..MaxPlanSeq
  /\ planId \in [Clients -> 0..MaxPlanSeq]
  /\ planEpoch \in [Clients -> 0..MaxIdentityEpoch]
  /\ claimed \subseteq Clients
  /\ receipt \subseteq Clients
  /\ effects \in [Clients -> Nat]
  /\ crashes \in 0..MaxCrashes

Init ==
  /\ live = Clients
  /\ idEpoch = [c \in Clients |-> 1]
  /\ checked = {}
  /\ planSeq = 0
  /\ planId = [c \in Clients |-> NoPlan]
  /\ planEpoch = [c \in Clients |-> 0]
  /\ claimed = {}
  /\ receipt = {}
  /\ effects = [c \in Clients |-> 0]
  /\ crashes = 0

Other(c) == IF c = 0 THEN 1 ELSE 0

LockFree ==
  /\ checked = {}
  /\ (claimed \ receipt) = {}

IssuePlan(c) ==
  /\ c \in live
  /\ Other(c) \in live
  /\ c \notin claimed
  /\ planId[c] = NoPlan
  /\ planSeq < MaxPlanSeq
  /\ planSeq' = planSeq + 1
  /\ planId' = [planId EXCEPT ![c] = planSeq + 1]
  /\ planEpoch' = [planEpoch EXCEPT ![c] = idEpoch[c]]
  /\ UNCHANGED <<live, idEpoch, checked, claimed, receipt, effects, crashes>>

CancelPlan(c) ==
  /\ planId[c] # NoPlan
  /\ c \notin claimed
  /\ planId' = [planId EXCEPT ![c] = NoPlan]
  /\ planEpoch' = [planEpoch EXCEPT ![c] = 0]
  /\ checked' = checked \ {c}
  /\ UNCHANGED <<live, idEpoch, planSeq, claimed, receipt, effects, crashes>>

RotateIdentity(c) ==
  /\ c \in live
  /\ idEpoch[c] < MaxIdentityEpoch
  /\ idEpoch' = [idEpoch EXCEPT ![c] = @ + 1]
  /\ UNCHANGED <<live, checked, planSeq, planId, planEpoch, claimed, receipt, effects, crashes>>

RecheckSurvivor(c) ==
  /\ c \in live
  /\ Other(c) \in live
  /\ c \notin claimed
  /\ c \notin checked
  /\ planId[c] # NoPlan
  /\ planEpoch[c] = idEpoch[c]     \* Reject stale plan after (volume_serial, file_index) change
  /\ (~Serialized \/ LockFree)
  /\ checked' = checked \cup {c}
  /\ UNCHANGED <<live, idEpoch, planSeq, planId, planEpoch, claimed, receipt, effects, crashes>>

RecordIntent(c) ==
  /\ c \in checked
  /\ c \notin claimed
  /\ planId[c] # NoPlan
  /\ planEpoch[c] = idEpoch[c]
  /\ claimed' = claimed \cup {c}
  /\ UNCHANGED <<live, idEpoch, checked, planSeq, planId, planEpoch, receipt, effects, crashes>>

Recycle(c) ==
  /\ c \in claimed
  /\ c \notin receipt
  /\ effects[c] = 0
  /\ c \in checked
  /\ planId[c] # NoPlan
  /\ planEpoch[c] = idEpoch[c]
  /\ live' = live \ {c}
  /\ effects' = [effects EXCEPT ![c] = @ + 1]
  /\ UNCHANGED <<idEpoch, checked, planSeq, planId, planEpoch, claimed, receipt, crashes>>

PersistReceipt(c) ==
  /\ c \in claimed
  /\ c \notin receipt
  /\ effects[c] > 0
  /\ receipt' = receipt \cup {c}
  /\ planId' = [planId EXCEPT ![c] = NoPlan]
  /\ planEpoch' = [planEpoch EXCEPT ![c] = 0]
  /\ UNCHANGED <<live, idEpoch, checked, planSeq, claimed, effects, crashes>>

CrashRestart ==
  /\ crashes < MaxCrashes
  /\ (checked # {} \/ (\E c \in Clients : planId[c] # NoPlan /\ c \notin claimed))
  /\ checked' = {}
  /\ planId' = [c \in Clients |-> IF c \in claimed THEN planId[c] ELSE NoPlan]
  /\ planEpoch' = [c \in Clients |-> IF c \in claimed THEN planEpoch[c] ELSE 0]
  /\ crashes' = crashes + 1
  /\ UNCHANGED <<live, idEpoch, planSeq, claimed, receipt, effects>>

Next ==
  \/ (\E c \in Clients :
        IssuePlan(c) \/ CancelPlan(c) \/ RotateIdentity(c)
        \/ RecheckSurvivor(c) \/ RecordIntent(c) \/ Recycle(c) \/ PersistReceipt(c))
  \/ CrashRestart

Spec == Init /\ [][Next]_vars

\* Core safety invariants:
AtLeastOneSurvivor == live # {}
AtMostOneEffect == \A c \in Clients : effects[c] <= 1
ReceiptMatchesGone == \A c \in Clients : c \in receipt => c \notin live

Safety == AtLeastOneSurvivor /\ AtMostOneEffect /\ ReceiptMatchesGone
====
