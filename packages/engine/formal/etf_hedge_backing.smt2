; ============================================================================
; ETF 成份股对冲“有依据”整篮数核 `backed_whole_baskets` 形式化证明 (SMT-LIB2)
; 运行方式: z3 packages/engine/formal/etf_hedge_backing.smt2
; 预期输出: 3 个反例查询均返回 unsat
; 建模：n = min(depth div B, cap)，B > 0，depth/cap >= 0（Rust 中为 u64，整数除法向下取整）
; ============================================================================
(set-logic QF_NIA)
(declare-const depth Int)
(declare-const B Int)
(declare-const cap Int)
(define-fun q () Int (div depth B))
(define-fun n () Int (ite (< q cap) q cap))
(define-fun valid () Bool (and (>= depth 0) (> B 0) (>= cap 0)))

; 反例 1：存在合法输入使整篮数 × B 超过真实买单深度 → 应 unsat
(push)
(assert valid)
(assert (> (* n B) depth))
(check-sat)
(pop)

; 反例 2：存在合法输入使深度不足一整篮（depth < B）却得到正的篮子数 → 应 unsat
(push)
(assert valid)
(assert (< depth B))
(assert (> n 0))
(check-sat)
(pop)

; 反例 3：存在合法输入使篮子数超过上限 cap 或为负 → 应 unsat
(push)
(assert valid)
(assert (or (> n cap) (< n 0)))
(check-sat)
(pop)
