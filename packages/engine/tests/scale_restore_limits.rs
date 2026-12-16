include!("../test-support/company_state/legacy_saved.rs");
include!("../test-support/company_state/legacy_saved_mut.rs");
use engine::account::StockCode;
use engine::money::Money;
use engine::session::{
    decode_save_slot, GameSession, NpcSetup, SaveDecodeLimits, SecurityCategory, SessionError,
    SessionSetup, StockExchange, StockSpec,
};
use engine::{AccountId, Intent, Side};

#[path = "company_operations/fixtures.rs"]
#[allow(dead_code)] // This collection test only needs the industrial opening fixture.
mod company_fixtures;

fn setup(retail_count: u32) -> SessionSetup {
    SessionSetup {
        company_system: None,
        dividend_tax_mode: None,
        flat_withholding_bp: None,
        rights_offering_enabled: false,
        issuer_repurchase_enabled: false,
        par_value_per_share: None,
        auto_corporate_foundation: false,
        report_frequency: None,
        company_operations: None,
        groups: Vec::new(),
        stocks: vec![StockSpec {
            code: StockCode("600101".to_string()),
            exchange: StockExchange::Shanghai,
            initial_price: Money::from_cents(1_000),
            category: SecurityCategory::MainBoard,
            limit_pct: 0.10,
            tick: Money::from_cents(1),
            total_shares: 10_000_000,
            float_shares: 1_000_000,
        }],
        npcs: NpcSetup {
            retail_count,
            inst_count: 1,
            hot_count: 1,
            retail_cash_median: Money::from_cents(10_000_000),
        },
        config: engine::GameConfig::proposed_defaults(),
        strategy_params: engine::StrategyParams {
            retail: engine::RetailParams {
                arrival_rate: 0.0,
                order_size_mean: 100,
                chase_prob: 0.0,
            },
            inst: engine::InstParams {
                margin: 0.05,
                order_size: 200,
            },
            hot: engine::HotParams {
                lookback: 3,
                trend_threshold: 0.02,
                order_size: 200,
            },
        },
        ticks_per_day: 10,
        auction_ticks: 0,
        closing_auction_ticks: 0,
        history_len: 5,
        t1_enabled: true,
        float_allocation: engine::FloatAllocation::random(),
        start_date: engine::CivilDate::from_iso("2030-01-07").expect("fixture date is valid"),
        simulation_policy_id: engine::SIMULATION_POLICY_ID.to_string(),
        etf_market: None,
        stabilization_fund: None,
        runtime_sync_policy: Default::default(),
    }
}

fn large_save() -> (GameSession, engine::SaveSlot) {
    let session = GameSession::new(setup(20_000), 39).expect("large fixture constructs");
    let save = session.save().expect("healthy save");
    assert_eq!(save.snapshot.accounts.len(), 20_003);
    (session, save)
}

#[test]
fn restore_rejects_deleted_account_state_without_mutating_the_source_session() {
    let (session, mut save) = large_save();
    let before =
        serde_json::to_vec(&session.save().expect("healthy save")).expect("source save serializes");
    save.retail_experience.remove(&AccountId(10_000));

    // 数值断言替代原文本断言 "retail experience account set"
    // （fault2025：散户经历账户集合与 setup 不完全一致）。
    assert!(matches!(
        GameSession::restore(&save),
        Err(SessionError::InvalidSave(fault)) if fault.code == 2025
    ));
    assert_eq!(
        serde_json::to_vec(&session.save().expect("healthy save")).unwrap(),
        before
    );
}

#[test]
fn restore_rejects_tampered_report_reference_without_mutating_the_source_session() {
    let session = GameSession::new(setup(1), 39).expect("fixture constructs");
    let mut save = session.save().expect("healthy save");
    let account = *save
        .information_states
        .keys()
        .next()
        .expect("institution information state exists");
    let company = legacy_saved(&save)
        .0
        .catalog()
        .id("C-600101")
        .expect("默认目录含 C-600101");
    let report = *save
        .public_library
        .reports_for_company(
            &company,
            save.public_library
                .latest_published_instant()
                .expect("seeded history contains public reports"),
        )
        .last()
        .expect("seeded company history contains a public report");
    // This tests reference validation, not the institution's random attention
    // schedule. Record a real, already-public report before corrupting its id.
    save.information_states
        .get_mut(&account)
        .unwrap()
        .record_acquisition(
            account,
            &save.public_library,
            report.id,
            report.published_at,
        )
        .expect("institution acquires an already-public report");
    let session = GameSession::restore(&save).expect("acquired-report fixture restores");
    let before =
        serde_json::to_vec(&session.save().expect("healthy save")).expect("source save serializes");
    let mut value: serde_json::Value = serde_json::from_slice(&before).expect("source JSON parses");
    let account = value["information_states"]
        .as_object()
        .and_then(|states| states.keys().next())
        .expect("institution information state exists")
        .clone();
    let company = value["information_states"][&account]["companies"]
        .as_object()
        .and_then(|companies| companies.keys().next())
        .expect("institution acquired a company report")
        .clone();
    let records = value["information_states"][&account]["companies"][&company]
        .as_array_mut()
        .expect("acquisition records are an array");
    let record = records
        .last_mut()
        .expect("institution acquired at least one report");
    record["id"] = serde_json::json!(9_999_999_u64);
    let bytes = serde_json::to_vec(&value).expect("tampered JSON serializes");
    let decoded = decode_save_slot(&bytes, &SaveDecodeLimits::default()).expect("shape decodes");

    // 数值断言替代原文本断言 "missing from the library"
    // （fault2115：引用的披露不在公开库）。
    assert!(matches!(
        GameSession::restore(&decoded),
        Err(SessionError::InvalidSave(fault)) if fault.code == 2115
    ));
    assert_eq!(
        serde_json::to_vec(&session.save().expect("healthy save")).unwrap(),
        before
    );
}

#[test]
fn decode_rejects_configured_body_limit_without_constructing_a_partial_save() {
    let (_, save) = large_save();
    let bytes = serde_json::to_vec(&save).expect("large save serializes");
    let limit = SaveDecodeLimits {
        max_total_bytes: bytes.len() - 1,
    };

    // 数值断言替代原文本断言 "decode limit"（fault1253：存档解码超字节上限）。
    assert!(matches!(
        decode_save_slot(&bytes, &limit),
        Err(SessionError::ResourceLimit(fault)) if fault.code == 1253
    ));
}

#[test]
fn company_collection_decodes_without_quota_and_restore_checks_stock_mapping() {
    const COMPANY_COUNT: usize = 257;
    let session = GameSession::new(setup(1), 39).expect("small fixture constructs");
    let mut save = session.save().expect("healthy save");
    let stock = &save.setup.stocks[0];
    let start = save.civil_clock.current_date;
    let mut template = company_fixtures::industrial_a(start);
    template.spec.listed_stock = Some(stock.code.clone());
    template.spec.issued_shares = stock.total_shares;
    // Only opening books are needed to exercise collection decoding. Generating two
    // years of company history here would add unrelated work to this short test.
    let companies = (0..COMPANY_COUNT)
        .map(|index| {
            let mut company = template.clone();
            company.spec.code = format!("collection-{index:03}");
            company
        })
        .collect::<Vec<_>>();
    *legacy_saved_mut(&mut save).0 = engine::company::CompanyOperations::new(
        engine::company::CompanyOperationsConfig {
            seed: 39,
            shock_params: company_fixtures::quiet_params(),
            catalog: company_fixtures::catalog_for(&companies),
            companies,
        },
        start,
    )
    .expect("independent opening books construct");

    let bytes = serde_json::to_vec(&save).expect("company collection serializes");
    let decoded = decode_save_slot(&bytes, &SaveDecodeLimits::default())
        .expect("company count alone must not prevent decoding");
    // The collection is structurally decodable, but these companies deliberately
    // share one listed stock. Removing the quota must preserve this actual error.
    // 数值断言替代原文本断言 "share count or mapping conflicts with setup stock"
    // （fault2098：公司股本或映射与 setup 股票冲突）。
    assert!(matches!(
        GameSession::restore(&decoded),
        Err(SessionError::InvalidSave(fault)) if fault.code == 2098
    ));
}

#[test]
fn restore_rejects_duplicate_order_id_without_mutating_the_source_session() {
    let mut session = GameSession::new(setup(1), 39).expect("fixture constructs");
    let code = session.stock_id("600101").expect("夹具股票必须在目录中");
    for _ in 0..2 {
        session
            .enqueue_player_intent(
                AccountId(0),
                Intent::PlaceLimit {
                    code,
                    side: Side::Buy,
                    price: engine::LimitPrice::Fixed(Money::from_cents(1_000)),
                    qty: 100,
                },
            )
            .expect("intent queues");
    }
    session.step().expect("healthy step");
    let before =
        serde_json::to_vec(&session.save().expect("healthy save")).expect("source save serializes");
    let mut save = session.save().expect("healthy save");
    GameSession::restore(&save).expect("two distinct resting orders restore");
    let orders = save.resting_orders.get_mut(&code).unwrap();
    assert_eq!(orders.len(), 2, "both player orders must rest");
    assert!(orders.iter().all(|order| order.owner == AccountId(0)));
    let duplicate_id = orders[0].id;
    assert_ne!(orders[1].id, duplicate_id);
    // Keep sequence, depth and reservations valid; only the identity is corrupt.
    orders[1].id = duplicate_id;

    let error = GameSession::restore(&save)
        .err()
        .expect("duplicate order id must be rejected");
    // 数值断言替代原文本等值断言 "…duplicate order id: {duplicate_id:?}"
    // （v5 判 B 校准：runtime/desk 镜像档的同 id 重复先于旧簿装载命中
    // 结构断言 fault2162——跨集合 id 重复；旧管线的 fault1038 为旧簿
    // 装载路径 DuplicateOrderId 压平码，runtime 下不可达。保留"重复
    // id 仍被拒绝"+"源会话状态不变"两断言，仅校准错误码）。
    assert!(
        matches!(&error, SessionError::InvalidSave(fault) if fault.code == 2162),
        "unexpected duplicate-order rejection: {error:?}"
    );
    assert_eq!(
        serde_json::to_vec(&session.save().expect("healthy save")).unwrap(),
        before
    );
}
