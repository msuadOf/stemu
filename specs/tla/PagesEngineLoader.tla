---- MODULE PagesEngineLoader ----
EXTENDS Naturals, FiniteSets

(*
  前端本地 WASM 行情引擎下载、编译与重试状态机形式化规约。
  对应实现：apps/web/src/host/pages-engine.ts

  建模核心异步交错：
  1. StartInitial ：页面打开时发起第 1 次预热下载；
  2. Retry        ：用户点击“重新加载”或失败后自动重试，递增 activeGen 发起新下载；
  3. AttemptFinishOk  ：某一代下载+编译成功；
  4. AttemptFinishErr ：某一代下载/超时/编译失败（可能是被重试取代的旧代际延迟失败）。

  通过常量 BuggyMode 区分：
  - BuggyMode = FALSE：修复后的协议（按 generation 令牌隔离，旧代际回调不得覆盖新代际的 phase 与 preparedFailed）。
  - BuggyMode = TRUE ：复现无 generation 保护时的竞态（旧代际延迟失败把已 ready 的新代际打成 error / preparedFailed = TRUE）。
*)

CONSTANTS
    MaxGen,     \* 有限状态空间的最大尝试代际（例如 3）
    BuggyMode   \* FALSE 验证修复版；TRUE 作为负向回归验证 TLC 能抓出旧代际覆盖 Bug

VARIABLES
    activeGen,       \* 当前最新有效尝试的代际号（0 表示尚未开始）
    phase,           \* 对外展示的加载阶段
    preparedFailed,  \* 当前预热句柄是否标记为失败
    inFlight         \* 尚未结算的异步尝试代际集合（SUBSET 1..MaxGen）

vars == <<activeGen, phase, preparedFailed, inFlight>>

Phases == {"idle", "downloading", "ready", "error"}

TypeOK ==
    /\ activeGen \in 0..MaxGen
    /\ phase \in Phases
    /\ preparedFailed \in BOOLEAN
    /\ inFlight \subseteq (1..MaxGen)

Init ==
    /\ activeGen = 0
    /\ phase = "idle"
    /\ preparedFailed = FALSE
    /\ inFlight = {}

\* 动作 1：首次预热启动（preparePagesEngine）
StartInitial ==
    /\ activeGen = 0
    /\ activeGen' = 1
    /\ phase' = "downloading"
    /\ preparedFailed' = FALSE
    /\ inFlight' = {1}

\* 动作 2：用户点击重新加载或触发重试（retryPagesEngine）
Retry ==
    /\ activeGen > 0
    /\ activeGen < MaxGen
    /\ activeGen' = activeGen + 1
    /\ phase' = "downloading"
    /\ preparedFailed' = FALSE
    /\ inFlight' = inFlight \union {activeGen + 1}

\* 动作 3：某个在途尝试 g 成功完成下载并编译
AttemptFinishOk ==
    \E g \in inFlight :
        /\ inFlight' = inFlight \ {g}
        /\ IF BuggyMode \/ g = activeGen
              THEN /\ phase' = "ready"
                   /\ preparedFailed' = FALSE
              ELSE UNCHANGED <<phase, preparedFailed>>
        /\ UNCHANGED <<activeGen>>

\* 动作 4：某个在途尝试 g 超时/网络中断/编译失败
AttemptFinishErr ==
    \E g \in inFlight :
        /\ inFlight' = inFlight \ {g}
        /\ IF BuggyMode \/ g = activeGen
              THEN /\ phase' = "error"
                   /\ preparedFailed' = TRUE
              ELSE UNCHANGED <<phase, preparedFailed>>
        /\ UNCHANGED <<activeGen>>

\* 有限状态空间终态：达到最大重试代际且所有在途尝试均已结算后允许保持终态
Done ==
    /\ activeGen = MaxGen
    /\ inFlight = {}
    /\ UNCHANGED vars

Next ==
    \/ StartInitial
    \/ Retry
    \/ AttemptFinishOk
    \/ AttemptFinishErr
    \/ Done

Fairness ==
    /\ WF_vars(AttemptFinishOk \/ AttemptFinishErr)

Spec == Init /\ [][Next]_vars /\ Fairness

(*
  安全不变量 1：phase = "ready" 时，preparedFailed 绝不能为 TRUE，且最新代际已完成。
*)
ReadyStateConsistent ==
    (phase = "ready") => (~preparedFailed /\ activeGen > 0 /\ activeGen \notin inFlight)

(*
  安全不变量 2：当最新代际仍在下载中（activeGen \in inFlight）时，
  旧代际的延迟失败绝不能把状态打成 error 或置 preparedFailed = TRUE。
*)
StaleAttemptCannotCorruptActive ==
    (activeGen \in inFlight) => (phase = "downloading" /\ ~preparedFailed)

(*
  安全不变量 3：preparedFailed 为 TRUE 当且仅当 phase = "error"。
*)
ErrorFlagMatchesPhase ==
    preparedFailed <=> (phase = "error")

(*
  活性属性：只要有在途尝试，最终必然全部结算，不会永久卡死在 downloading。
*)
InFlightEventuallyDrains ==
    (inFlight # {}) ~> (inFlight = {})

====
