//! 对照同一初始市场的自然交易与一次真实 ETF 买入需求。仅供离线研究。
#[path = "../../market-emergence/setup.rs"]
mod setup;

#[test]
fn demand_can_expand_issuance_and_increase_real_stock_holdings() {
    let baseline = std::thread::spawn(|| observe(false));
    let demand = observe(true);
    let control = baseline.join().expect("对照组异常退出");
    println!("自然交易 {control:?}\n提交买单 {demand:?}");
    assert_eq!(control.initial, demand.initial);
    assert_eq!(control.player, 0);
    assert_eq!(demand.player, 10_000_000);
    assert_eq!(demand.initial_issued, control.initial_issued);
    assert!(demand.issued > demand.initial_issued);
    assert!(demand.issued > control.issued);
    for i in 0..2 {
        assert!(demand.assets[i] > control.assets[i]);
        assert!(demand.assets[i] > demand.initial[i]);
    }
}

use engine::{
    AccountId, AccountKind, EtfConstituentWeight, EtfMarketConfig, GameSession, Intent, LimitPrice,
    Money, RuntimeSyncPolicy, SecurityCategory, Side, StockCode, StockExchange, StockSpec,
};

const COMPONENTS: [&str; 2] = ["600101", "002156"];

#[derive(Debug)]
struct Observation {
    initial: [u64; 2],
    assets: [u64; 2],
    initial_issued: u64,
    issued: u64,
    player: u64,
}

fn observe(order: bool) -> Observation {
    let mut setup = setup::setup(false, 1);
    setup.runtime_sync_policy = RuntimeSyncPolicy::EveryTick;
    setup
        .stocks
        .retain(|s| COMPONENTS.contains(&s.code.0.as_str()));
    setup.config.starting_cash = Money::from_cents(50_000_000_000);
    let etf = StockCode("510300".into());
    setup.stocks.push(StockSpec {
        code: etf.clone(),
        exchange: StockExchange::Shanghai,
        initial_price: Money::from_cents(400),
        category: SecurityCategory::BroadMarketEtf,
        limit_pct: 0.10,
        tick: Money::from_cents(1),
        total_shares: 50_000_000,
        float_shares: 20_000_000,
    });
    setup.etf_market = Some(EtfMarketConfig {
        etf_code: etf.clone(),
        constituents: COMPONENTS
            .into_iter()
            .map(|code| EtfConstituentWeight {
                code: StockCode(code.into()),
                weight_bp: 5000,
            })
            .collect(),
        hedging_enabled: true,
    });
    let mut session = GameSession::new(setup.clone(), 42).unwrap();
    let roster = session.account_roster();
    let channel: Vec<_> = roster
        .iter()
        .copied()
        .filter(|id| session.account(*id).unwrap().kind() == AccountKind::EtfMarketMaker)
        .collect();
    assert_eq!(channel.len(), 1);
    let channel = channel[0];
    let owner = session.account(channel).unwrap();
    assert_eq!(owner.cash().cents(), 0);
    assert!(owner.positions().values().all(|p| p.qty() == 0));
    let fund = session.stock_id(&etf.0).unwrap();
    let inspect = |s: &GameSession| {
        let vault = s.etf_custody().unwrap();
        let qty = |id, code| {
            s.account(id)
                .unwrap()
                .position(&code)
                .map_or(0, |p| p.qty())
        };
        let total = |code| roster.iter().map(|id| qty(*id, code)).sum::<u64>();
        assert_eq!(total(fund), vault.issued_shares);
        COMPONENTS.map(|code| {
            let spec = setup
                .stocks
                .iter()
                .find(|item| item.code.0 == code)
                .unwrap();
            let id = s.stock_id(code).unwrap();
            let locked = vault.locked_constituents[&spec.code];
            assert_eq!(total(id) + locked, spec.float_shares);
            // 专户与托管相互划转不产生净买入。待补库和现金替代不计入股票。
            qty(channel, id) + locked
        })
    };
    let mut assets = inspect(&session);
    for _ in 0..=setup.auction_ticks {
        session.step().unwrap();
        assets = inspect(&session);
    }
    let initial = assets;
    let initial_issued = session.etf_custody().unwrap().issued_shares;
    if order {
        for _ in 0..10 {
            session
                .enqueue_player_intent(
                    AccountId(0),
                    Intent::PlaceLimit {
                        code: fund,
                        side: Side::Buy,
                        price: LimitPrice::Highest,
                        qty: 1_000_000,
                    },
                )
                .unwrap();
        }
    }
    for _ in 0..40 {
        session.step().unwrap();
        assets = inspect(&session);
    }
    Observation {
        initial,
        assets,
        initial_issued,
        issued: session.etf_custody().unwrap().issued_shares,
        player: session
            .account(AccountId(0))
            .unwrap()
            .position(&fund)
            .map_or(0, |p| p.qty()),
    }
}
