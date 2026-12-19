//! GameSession → runtime World 投影桥（批 8a：接线地基）。
//!
//! 职责：把 `SessionSetup`（**确定性配置面**：股票规格/相位参数）
//! 投影为 `WorldSpec`，使 runtime 世界与会话同构——step_frame 改接 runtime
//! 的第一步（F §4 协调者构造参数来源）。
//!
//! **本批覆盖面（诚实登记）**：setup（ticks_per_day/auction_ticks/closing/
//! order_ttl/history）、StockSpec→DeskStockSpec（交易所/初始价/板块涨跌幅/
//! 单笔上限差异）、GameConfig 直传。**未覆盖**（下一批）：
//! - 账户面投影（名册现金/持仓/T+1/在途 → GroupAccount 初值）：需要
//!   initial_allocation 与运行时账户布局的读取面；
//! - 事件流 seq/TickFrame 公共视图（协调者全局域，F §6.1）；
//! - SavedRuntimeState ↔ DayEndCandidate/三方终态映射（F §8）；
//! - 旧管线退役顺序（pipeline 执行体 → coordinator 调用替换）。

use super::decision::{DecisionSetup, NpcProfile};
use super::watchdog::WatchdogConfig;
use super::world::{DeskStockSpec, WorldSpec};
use crate::strategy::StrategyData;
use crate::SessionSetup;
use std::sync::Arc;
use std::time::Duration;

/// 从会话确定性配置面构造 WorldSpec（决策装配与账户初值由调用方补充）。
/// 入参取 `SessionSetup`（宿主构造会话时本就持有），不耦合 GameSession
/// 私有状态面。
///
/// 防御式：股票规格非法（非正初始价）显式报错，不静默钳制。
pub fn world_spec_from_setup(
    setup: &SessionSetup,
    decision: Option<DecisionSetup>,
    script_for: Box<dyn Fn(super::GroupIdx) -> super::group::GroupScript>,
) -> Result<WorldSpec, String> {
    if setup.ticks_per_day == 0 {
        return Err("world_spec_from_setup：ticks_per_day 为零".to_owned());
    }
    let stocks: Vec<DeskStockSpec> = setup
        .stocks
        .iter()
        .map(|s| {
            let price = s.initial_price.cents();
            if price <= 0 {
                return Err(format!(
                    "world_spec_from_session：股票 {:?} 初始价非正（{price} 分）",
                    s.code.0
                ));
            }
            // 涨跌幅浮点 → 基点（对齐 desk 口径；构造期已验证为精确基点率）。
            let bps = (s.limit_pct * 10_000.0).round() as u32;
            Ok(DeskStockSpec {
                exchange: s.exchange,
                initial_price: price,
                limit_bps: bps,
                // 单笔上限按证券类别（主板/创业板 × 限价/市价差异，F §7 行 4）。
                max_order_qty_limit: s.category.max_order_qty(false),
                max_order_qty_market: s.category.max_order_qty(true),
                stamp_tax_exempt: s.category.is_stamp_tax_exempt(),
                // D3a-2：种子日 K 由 from_session 覆盖（bridge 默认空——
                // 无会话来源的世界从零起）。
                initial_daily_bars: Vec::new(),
                initial_recent_prices: Vec::new(),
                initial_traded_days: 0,
                // D5 restore 链最后一层：日内行情聚合种子由 from_session
                // 覆盖（bridge 缺省 None——构造零点）。
                initial_market: None,
                initial_public_cutoff: 0,
            })
        })
        .collect::<Result<_, _>>()?;
    Ok(WorldSpec {
        initial_plan_books: Vec::new(),
        initial_repurchase_projections: Default::default(),
        admin_treasury_bindings: Vec::new(),
        initial_desk_orders: Vec::new(),
        initial_desk_next_serial: Vec::new(),
        n_groups: 1, // 缺省单组；组数按名册规模推导由账户面接线批补
        accounts_per_group: 0,
        initial_cash: 0,
        initial_shares: Vec::new(),
        // D3a-2c 件1：成本基初值由 from_session 覆盖（bridge 缺省零——
        // 无会话来源的世界从零起）。
        initial_invested: Vec::new(),
        initial_recovered: Vec::new(),
        initial_ever_held: Vec::new(),
        // D5 restore 链最后一层：T+1 冻结与在途买占用由 from_session
        // 覆盖（bridge 缺省零——无会话来源的世界从零起）。
        initial_frozen_today: Vec::new(),
        initial_purse_held: Vec::new(),
        // Sol 终审四审预留族：在途卖余量镜像由 from_session 覆盖（bridge
        // 缺省零——无会话来源的世界从零起）。
        initial_pending_sell: Vec::new(),
        script_for,
        chunk: 512,
        watchdog: WatchdogConfig {
            normal: Duration::from_secs(30),
            long: Duration::from_secs(120),
        },
        rounds_cap: 8,
        stocks,
        // Sol 终审四审 A4 判决点：此前用默认 GameConfig 覆盖传入配置
        // ——价格笼子/费则/整手等会话级差异（如禁笼子 fixture）被静默
        // 丢弃，session 18 例价格规则族显红。改为透传 setup.config。
        config: Arc::new(setup.config.clone()),
        ticks_per_day: setup.ticks_per_day,
        auction_ticks: setup.auction_ticks,
        closing_auction_ticks: setup.closing_auction_ticks,
        order_ttl_ticks: 1_000_000,
        // Sol 二审修复集 6：history_len 从会话 setup 贯通（此前硬编码
        // 16——会话设 32 时 desk 价格窗只给 16 条，恢复校验即失败）。
        history_len: setup.history_len,
        initial_committed_tick: 0,
        initial_day_start_tick: None,
        initial_last_day_end_tick: None,
        decision,
        rights_computer: None,
        initial_cash_override: None,
        plan_factory: None,
        belief_seeds: Vec::new(),
        library: None,
        // D3a-2c 件2：根组装投影与 civil 基线由 from_session 覆盖（bridge
        // 缺省——无会话来源的世界 observe 直调不可用/自然日零点）。
        root_projection: None,
        calendar_start_date: setup.start_date,
        civil_start_date: setup.start_date,
    })
}

/// 决策装配缺省：全 retail 侧写（账户面接线前的最小可跑形态）。
pub fn default_retail_decision(count: usize, seed_base: u64) -> DecisionSetup {
    DecisionSetup {
        profiles: (0..count)
            .map(|i| NpcProfile {
                strategy: StrategyData::retail(0.30, 200, 0.35),
                seed: seed_base.wrapping_add(i as u64),
                next_due: (i % 8) as u64,
                // 缺省装配无会话来源：base 用策略群体基准（D5 #2 起
                // evaluate 门消费；生产路径经 from_session 投影个体值）。
                attention_base: 0.30,
                retail_style: Some(crate::strategy::RetailStyle::Noise),
            })
            .collect(),
        attention_gap_ticks: 4,
    }
}

/// 账户面投影（批 8c：step_frame 切换前置）：会话账户 → WorldSpec 账户初值
/// （现金/持仓/成本基按股数值矩阵）。经公开面 `account_strategy_profiles`
/// （全 NPC id）+ `account(id)`（现金/持仓）读取；玩家账户无策略侧写不在
/// 其中——玩家组接线（F §6.3）时并入，登记。
///
/// 返回 (initial_cash_override, initial_shares, initial_invested,
/// initial_recovered, initial_frozen_today, account_ids)：ids 供 AccountId ↔
/// Owner 映射对齐（批 8d 存档映射）。D3a-2c 件1：invested/recovered 自
/// session positions 累计器直取（零量条目也取数值——qty=0 时
/// cost_price=None，数值无消费者）。D5 restore 链最后一层：t1_locked
/// （T+1 当日冻结）投影——restore 后组侧冻结权威自此起步，否则回写
/// 整值同步清零 save 前冻结。
pub fn accounts_projection_from_session(
    session: &crate::GameSession,
    n_stocks: usize,
) -> super::type_aliases::SessionAccountProjection {
    // B3 远程登录：名册取全量账户（id 升序）而非仅有策略的 NPC——共享
    // 市场的动态加入成员（无策略 Player，意图只走 ExternalPlan 路由）
    // 必须在 id_map 内，否则 owner 路由显式失败。账户 0 仍由下方惯例位
    // 先行并入，此处跳过。
    let roster = session.account_roster();
    let mut cash = Vec::with_capacity(roster.len() + 1);
    let mut shares = Vec::with_capacity(roster.len() + 1);
    let mut invested = Vec::with_capacity(roster.len() + 1);
    let mut recovered = Vec::with_capacity(roster.len() + 1);
    let mut frozen = Vec::with_capacity(roster.len() + 1);
    let mut ever_held = Vec::with_capacity(roster.len() + 1);
    let mut ids = Vec::with_capacity(roster.len() + 1);
    // 玩家并入（F §6.3 资源持有者同构）：AccountId(0) 惯例位先行。
    if let Some(player) = session.account(crate::AccountId(0)) {
        let mut row = vec![0u64; n_stocks];
        let mut row_inv = vec![0i64; n_stocks];
        let mut row_rec = vec![0i64; n_stocks];
        let mut row_frozen = vec![0u64; n_stocks];
        let mut row_ever = vec![false; n_stocks];
        for (code, position) in player.positions() {
            let idx = code.0 as usize;
            if idx < n_stocks {
                row[idx] = position.qty();
                row_inv[idx] = position.invested_cents();
                row_rec[idx] = position.recovered_cents();
                row_frozen[idx] = position.t1_locked();
                row_ever[idx] = position.qty() == 0;
            }
        }
        cash.push(player.cash().cents());
        shares.push(row);
        invested.push(row_inv);
        recovered.push(row_rec);
        frozen.push(row_frozen);
        ever_held.push(row_ever);
        ids.push(crate::AccountId(0));
    }
    for id in roster {
        if id == crate::AccountId(0) {
            continue;
        }
        let Some(account) = session.account(id) else {
            continue;
        };
        let mut row = vec![0u64; n_stocks];
        let mut row_inv = vec![0i64; n_stocks];
        let mut row_rec = vec![0i64; n_stocks];
        let mut row_frozen = vec![0u64; n_stocks];
        let mut row_ever = vec![false; n_stocks];
        for (code, position) in account.positions() {
            let idx = code.0 as usize;
            if idx < n_stocks {
                row[idx] = position.qty();
                row_inv[idx] = position.invested_cents();
                row_rec[idx] = position.recovered_cents();
                row_frozen[idx] = position.t1_locked();
                row_ever[idx] = position.qty() == 0;
            }
        }
        cash.push(account.cash().cents());
        shares.push(row);
        invested.push(row_inv);
        recovered.push(row_rec);
        frozen.push(row_frozen);
        ever_held.push(row_ever);
        ids.push(id);
    }
    (cash, shares, invested, recovered, frozen, ever_held, ids)
}
