; ============================================================================
; 宽基 ETF 托管专户 + 实物申购/赎回 + 二级市场撮合 守恒性形式化证明 (SMT-LIB2)
; 运行方式: z3 packages/engine/formal/etf_conservation.smt2
; 预期输出: 全部 4 个反例查询均返回 unsat（证明在全称整数空间内不存在破坏守恒的反例）
; ============================================================================
(set-logic QF_NIA)

; ---- 常量：篮子单位与 2 只代表性成份股的 PCF（推广到 N 只同理，因逐股线性可加） ----
(declare-const B Int)         ; basket_unit_shares (> 0)
(declare-const pcf1 Int)      ; 成份股 1 每篮子股数 (> 0)
(declare-const pcf2 Int)      ; 成份股 2 每篮子股数 (> 0)
(declare-const F1 Int)        ; 成份股 1 初始总流通股本
(declare-const F2 Int)        ; 成份股 2 初始总流通股本
(declare-const C0 Int)        ; 全市场初始总现金（单位：分）

; ---- 状态变量（交易前）：账户总现金、累计税费、账户持仓总和、托管锁仓、ETF 发行总量 ----
(declare-const cash_sum Int)
(declare-const fee_sum Int)
(declare-const acct_s1 Int)
(declare-const acct_s2 Int)
(declare-const acct_etf Int)
(declare-const vault_s1 Int)
(declare-const vault_s2 Int)
(declare-const vault_etf Int)
(declare-const baskets Int)   ; 当前已发行篮子数 (>= 0)

; ---- 守恒不变量定义 ----
(define-fun valid_params () Bool
  (and (> B 0) (> pcf1 0) (> pcf2 0) (>= F1 0) (>= F2 0) (>= C0 0)))

(define-fun invariant (
    (c Int) (f Int) (a1 Int) (a2 Int) (ae Int)
    (v1 Int) (v2 Int) (ve Int) (k Int)
  ) Bool
  (and
    (>= c 0) (>= f 0) (>= a1 0) (>= a2 0) (>= ae 0)
    (>= v1 0) (>= v2 0) (>= ve 0) (>= k 0)
    ; 公理 1: 全市场现金守恒
    (= (+ c f) C0)
    ; 公理 2: 成份股股权守恒（交易账户 + 托管专户 == 初始流通股本）
    (= (+ a1 v1) F1)
    (= (+ a2 v2) F2)
    ; 公理 3: ETF 100% 实物篮子足额抵押守恒
    (= ae ve)
    (= ve (* k B))
    (= v1 (* k pcf1))
    (= v2 (* k pcf2))))

; ============================================================================
; 证明 1 (Base Case): 开局从成份股流通盘划入 k0 篮子至托管专户铸造初始 ETF
; ============================================================================
(push)
(declare-const k0 Int)
(assert valid_params)
(assert (>= k0 0))
(assert (<= (* k0 pcf1) F1))
(assert (<= (* k0 pcf2) F2))
; 初始状态赋值
(assert (= cash_sum C0))
(assert (= fee_sum 0))
(assert (= vault_s1 (* k0 pcf1)))
(assert (= vault_s2 (* k0 pcf2)))
(assert (= acct_s1 (- F1 vault_s1)))
(assert (= acct_s2 (- F2 vault_s2)))
(assert (= vault_etf (* k0 B)))
(assert (= acct_etf vault_etf))
(assert (= baskets k0))
; 寻找不变量被破坏的反例
(assert (not (invariant cash_sum fee_sum acct_s1 acct_s2 acct_etf vault_s1 vault_s2 vault_etf baskets)))
(check-sat) ; 必须为 unsat
(pop)

; ============================================================================
; 证明 2 (Inductive Step - 二级市场撮合成交): 买方付 amount+buyer_fee，卖方收 amount-seller_fee
; ============================================================================
(push)
(declare-const amount Int)
(declare-const buyer_fee Int)
(declare-const seller_fee Int)
(declare-const qty Int)
(declare-const cash_sum_next Int)
(declare-const fee_sum_next Int)
(assert valid_params)
(assert (invariant cash_sum fee_sum acct_s1 acct_s2 acct_etf vault_s1 vault_s2 vault_etf baskets))
; 合法成交前提
(assert (> amount 0))
(assert (>= buyer_fee 0))
(assert (>= seller_fee 0))
(assert (<= seller_fee amount))
(assert (<= (+ amount buyer_fee) cash_sum))
(assert (> qty 0))
; 成交转移：买方减 (amount + buyer_fee)，卖方加 (amount - seller_fee)，累计税费加 (buyer_fee + seller_fee)
(assert (= cash_sum_next (- (+ cash_sum (- amount seller_fee)) (+ amount buyer_fee))))
(assert (= fee_sum_next (+ fee_sum buyer_fee seller_fee)))
; 股票在买卖双方间等量转移，账户总持仓与托管专户不变
(assert (not (invariant cash_sum_next fee_sum_next acct_s1 acct_s2 acct_etf vault_s1 vault_s2 vault_etf baskets)))
(check-sat) ; 必须为 unsat
(pop)

; ============================================================================
; 证明 3 (Inductive Step - 一级市场实物申购 Creation): 扣 d 篮子成份股 -> 锁仓 -> 铸造 d*B 份 ETF
; ============================================================================
(push)
(declare-const d Int)
(declare-const acct_s1_n Int)
(declare-const acct_s2_n Int)
(declare-const acct_etf_n Int)
(declare-const vault_s1_n Int)
(declare-const vault_s2_n Int)
(declare-const vault_etf_n Int)
(declare-const baskets_n Int)
(assert valid_params)
(assert (invariant cash_sum fee_sum acct_s1 acct_s2 acct_etf vault_s1 vault_s2 vault_etf baskets))
; 合法申购前提：AP 账户持有足够成份股
(assert (> d 0))
(assert (>= acct_s1 (* d pcf1)))
(assert (>= acct_s2 (* d pcf2)))
; 状态转移（纯实物，零现金变化）
(assert (= acct_s1_n (- acct_s1 (* d pcf1))))
(assert (= acct_s2_n (- acct_s2 (* d pcf2))))
(assert (= vault_s1_n (+ vault_s1 (* d pcf1))))
(assert (= vault_s2_n (+ vault_s2 (* d pcf2))))
(assert (= acct_etf_n (+ acct_etf (* d B))))
(assert (= vault_etf_n (+ vault_etf (* d B))))
(assert (= baskets_n (+ baskets d)))
(assert (not (invariant cash_sum fee_sum acct_s1_n acct_s2_n acct_etf_n vault_s1_n vault_s2_n vault_etf_n baskets_n)))
(check-sat) ; 必须为 unsat
(pop)

; ============================================================================
; 证明 4 (Inductive Step - 一级市场实物赎回 Redemption): 扣 d*B 份 ETF -> 注销 -> 释放 d 篮子成份股
; ============================================================================
(push)
(declare-const d Int)
(declare-const acct_s1_n Int)
(declare-const acct_s2_n Int)
(declare-const acct_etf_n Int)
(declare-const vault_s1_n Int)
(declare-const vault_s2_n Int)
(declare-const vault_etf_n Int)
(declare-const baskets_n Int)
(assert valid_params)
(assert (invariant cash_sum fee_sum acct_s1 acct_s2 acct_etf vault_s1 vault_s2 vault_etf baskets))
; 合法赎回前提：AP 账户持有足够 ETF 且已发行篮子数 >= d
(assert (> d 0))
(assert (<= d baskets))
(assert (>= acct_etf (* d B)))
; 状态转移（纯实物，零现金变化）
(assert (= acct_etf_n (- acct_etf (* d B))))
(assert (= vault_etf_n (- vault_etf (* d B))))
(assert (= vault_s1_n (- vault_s1 (* d pcf1))))
(assert (= vault_s2_n (- vault_s2 (* d pcf2))))
(assert (= acct_s1_n (+ acct_s1 (* d pcf1))))
(assert (= acct_s2_n (+ acct_s2 (* d pcf2))))
(assert (= baskets_n (- baskets d)))
(assert (not (invariant cash_sum fee_sum acct_s1_n acct_s2_n acct_etf_n vault_s1_n vault_s2_n vault_etf_n baskets_n)))
(check-sat) ; 必须为 unsat
(pop)
