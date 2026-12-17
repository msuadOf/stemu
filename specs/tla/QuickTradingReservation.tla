---- MODULE QuickTradingReservation ----
EXTENDS Integers, FiniteSets

(*
  前端 QuickTrading 本地买单预占（reservations）异步状态机形式化规约。
  对应实现：apps/web/src/app/quick-trading.ts

  建模核心异步交错：
  1. StartSubmit：发起异步下单，在本地记录 <<timelineVer, engineTick>> 预占，置 pending = TRUE；
  2. EngineAdvance：引擎推进 tick，前端调用 advance(snapshot)；
  3. RollbackTick：读档/回退导致 snapshot.tick < lastTick，递增 timelineVer 消除 tick ABA 问题；
  4. FinishSubmitOk / FinishSubmitErr：异步下单结束（成功或抛错）；
  5. CancelAll：用户一键全撤；
  6. Reset：会话重置（epoch 与 timelineVer 递增）。

  通过常量 BuggyMode 区分：
  - BuggyMode = FALSE：修复后的协议（finally 补清、advance 清理、timelineVer + tick 双重防 ABA）。
  - BuggyMode = TRUE ：复现旧版 38.86 亿元僵尸预占 Bug（advance 在 pending 时跳过清理且 finally 不补清）。
*)

CONSTANTS
    MaxTick,      \* 有限状态空间的最大 tick（例如 2）
    MaxEpoch,     \* 有限状态空间的最大会话 epoch（例如 1）
    MaxTimeline,  \* 有限状态空间的最大时间线回退代际（例如 1）
    BuggyMode     \* FALSE 验证修复版；TRUE 作为负向回归验证 TLC 能抓出旧版竞态

VARIABLES
    engineTick,      \* 权威引擎当前 tick（0..MaxTick）
    lastTick,        \* 前端上次处理的 tick 游标（-1..MaxTick）
    epoch,           \* 前端当前会话代际（0..MaxEpoch）
    timelineVer,     \* 单调递增时间线代际，防止 Rollback -> Advance 造成 tick ABA（0..MaxTimeline）
    pending,         \* 是否存在在途 submitDraft（BOOLEAN）
    inFlightKey,     \* 在途 submitDraft 的预占键 <<ver, tick>>（<<-1, -1>> 表示无）
    inFlightEpoch,   \* 在途 submitDraft 发起时的 epoch（-1 表示无）
    reservations     \* 当前前端本地预占集合（SUBSET ((0..MaxTimeline) \X (0..MaxTick))）

vars == <<engineTick, lastTick, epoch, timelineVer, pending, inFlightKey, inFlightEpoch, reservations>>

NoKey == <<-1, -1>>
ResDomain == (0..MaxTimeline) \X (0..MaxTick)

\* 修复版清理规则：仅保留属于当前 <<timelineVer, engineTick>> 的预占，过期、回退及 ABA 残留一律清除
PruneStale(res, curVer, curTick) == { r \in res : r = <<curVer, curTick>> }

TypeOK ==
    /\ engineTick \in 0..MaxTick
    /\ lastTick \in (-1)..MaxTick
    /\ epoch \in 0..MaxEpoch
    /\ timelineVer \in 0..MaxTimeline
    /\ pending \in BOOLEAN
    /\ inFlightKey \in ResDomain \union {NoKey}
    /\ inFlightEpoch \in (-1)..MaxEpoch
    /\ reservations \subseteq ResDomain

Init ==
    /\ engineTick = 0
    /\ lastTick = 0
    /\ epoch = 0
    /\ timelineVer = 0
    /\ pending = FALSE
    /\ inFlightKey = NoKey
    /\ inFlightEpoch = -1
    /\ reservations = {}

\* 动作 1：发起异步下单（submitDraft 进入 pending，记录当前 <<timelineVer, engineTick>> 预占）
StartSubmit ==
    /\ ~pending
    /\ pending' = TRUE
    /\ inFlightKey' = <<timelineVer, engineTick>>
    /\ inFlightEpoch' = epoch
    /\ reservations' = reservations \union {<<timelineVer, engineTick>>}
    /\ UNCHANGED <<engineTick, lastTick, epoch, timelineVer>>

\* 动作 2：异步下单成功返回（submitDraft 的 finally 块）
FinishSubmitOk ==
    /\ pending
    /\ pending' = FALSE
    /\ inFlightKey' = NoKey
    /\ inFlightEpoch' = -1
    /\ IF BuggyMode
          THEN reservations' = reservations
          ELSE IF inFlightEpoch = epoch
                  THEN reservations' = PruneStale(reservations, timelineVer, engineTick)
                  ELSE reservations' = reservations
    /\ UNCHANGED <<engineTick, lastTick, epoch, timelineVer>>

\* 动作 3：异步下单失败抛错（enqueue catch 移除本次预占 + finally 补清）
FinishSubmitErr ==
    /\ pending
    /\ pending' = FALSE
    /\ inFlightKey' = NoKey
    /\ inFlightEpoch' = -1
    /\ IF BuggyMode
          THEN reservations' = reservations \ {inFlightKey}
          ELSE IF inFlightEpoch = epoch
                  THEN reservations' = PruneStale(reservations \ {inFlightKey}, timelineVer, engineTick)
                  ELSE reservations' = reservations
    /\ UNCHANGED <<engineTick, lastTick, epoch, timelineVer>>

\* 动作 4：引擎推进一个 tick，前端执行 advance(snapshot)
EngineAdvance ==
    /\ engineTick < MaxTick
    /\ engineTick' = engineTick + 1
    /\ lastTick' = engineTick + 1
    /\ IF BuggyMode
          THEN reservations' = IF pending THEN reservations ELSE { r \in reservations : r[2] >= engineTick + 1 }
          ELSE reservations' = IF pending THEN reservations ELSE PruneStale(reservations, timelineVer, engineTick + 1)
    /\ UNCHANGED <<epoch, timelineVer, pending, inFlightKey, inFlightEpoch>>

\* 动作 5：读档/时间线回退导致 snapshot.tick < lastTick（递增 timelineVer 防止 tick ABA）
RollbackTick ==
    /\ engineTick > 0
    /\ timelineVer < MaxTimeline
    /\ \E newTick \in 0..(engineTick - 1) :
        /\ engineTick' = newTick
        /\ lastTick' = newTick
        /\ timelineVer' = timelineVer + 1
        /\ IF BuggyMode
              THEN reservations' = reservations
              ELSE reservations' = IF pending THEN reservations ELSE PruneStale(reservations, timelineVer + 1, newTick)
    /\ UNCHANGED <<epoch, pending, inFlightKey, inFlightEpoch>>

\* 动作 6：一键全撤（cancelAll）
CancelAll ==
    /\ IF BuggyMode
          THEN reservations' = reservations
          ELSE reservations' = IF pending THEN reservations ELSE PruneStale(reservations, timelineVer, engineTick)
    /\ UNCHANGED <<engineTick, lastTick, epoch, timelineVer, pending, inFlightKey, inFlightEpoch>>

\* 动作 7：会话重置（reset）
Reset ==
    /\ epoch < MaxEpoch
    /\ timelineVer < MaxTimeline
    /\ epoch' = epoch + 1
    /\ timelineVer' = timelineVer + 1
    /\ pending' = FALSE
    /\ inFlightKey' = NoKey
    /\ inFlightEpoch' = -1
    /\ reservations' = {}
    /\ lastTick' = -1
    /\ UNCHANGED <<engineTick>>

Next ==
    \/ StartSubmit
    \/ FinishSubmitOk
    \/ FinishSubmitErr
    \/ EngineAdvance
    \/ RollbackTick
    \/ CancelAll
    \/ Reset

Fairness ==
    /\ WF_vars(FinishSubmitOk \/ FinishSubmitErr)
    /\ WF_vars(EngineAdvance)

Spec == Init /\ [][Next]_vars /\ Fairness

(*
  核心安全不变量（Safety）：
  只要当前没有在途 submitDraft（~pending），本地预占集合中绝不能残留任何
  非当前 <<timelineVer, engineTick>> 的僵尸预占（含过期、回退及 ABA 残留）。
*)
NoZombieReservationWhenIdle ==
    (~pending) => (\A r \in reservations : r = <<timelineVer, engineTick>>)

(*
  核心活性属性（Liveness）：
  一旦存在任何与当前 <<timelineVer, engineTick>> 不一致的残留预占，
  在在途请求结算的弱公平性下，最终必然全部被清理，不会永久锁死资金。
*)
EventualStaleCleanup ==
    (\E r \in reservations : r # <<timelineVer, engineTick>>) ~> (\A r \in reservations : r = <<timelineVer, engineTick>>)

====
