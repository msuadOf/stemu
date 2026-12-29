//! GameConfig 与 ConfigError 契约测试：构造校验、serde 往返、默认值、费用计算与 crate re-export。

use engine::config::ConfigError;
use engine::money::Money;
use engine::GameConfig;

#[test]
fn config_error_invalid_rate_constructs_and_displays() {
    let e = ConfigError::InvalidRate {
        field: "commission_rate",
        rate: -0.1,
        reason: "negative".to_string(),
    };
    let s = e.to_string();
    assert!(s.contains("commission_rate"), "missing field: {s}");
    assert!(s.contains("-0.1"), "missing rate value: {s}");
    assert!(s.contains("negative"), "missing reason: {s}");
}

#[test]
fn config_error_invalid_limit_constructs_and_displays() {
    let e = ConfigError::InvalidLimit {
        field: "default_limit",
        limit: 0.0,
    };
    let s = e.to_string();
    assert!(s.contains("default_limit"), "missing field: {s}");
    assert!(s.contains("0"), "missing limit value: {s}");
}

#[test]
fn config_error_invalid_lot_size_constructs_and_displays() {
    let e = ConfigError::InvalidLotSize(0);
    let s = e.to_string();
    assert!(s.contains("0"), "missing lot_size value: {s}");
}

#[test]
fn config_error_invalid_cash_constructs_and_displays() {
    let e = ConfigError::InvalidCash(Money::from_cents(-1));
    let s = e.to_string();
    assert!(s.contains("-1"), "missing cash cents value: {s}");
}

// GameConfig serde 往返必须完整保留配置字段。
// 直接用公开字段构造 fixture，避免构造校验改变 serde 测试输入。

/// 构造一份合法的 GameConfig 实例，供 round-trip 测试复用。
fn sample_config() -> GameConfig {
    GameConfig {
        commission_rate: 0.00025,
        commission_min: Money::from_cents(500),
        stamp_tax_rate: 0.0005,
        default_limit: 0.10,
        st_limit: 0.10,
        price_cage_enabled: true,
        lot_size: 100,
        starting_cash: Money::from_cents(10_000_000),
        intraday_u_curve_enabled: false,
        strategy_mode: engine::StrategyMode::Real,
        simple_passive_only: false,
    }
}

#[test]
fn price_cage_configuration_is_explicit_and_preserves_disabled_state() {
    let mut value = serde_json::to_value(GameConfig::proposed_defaults()).unwrap();
    assert_eq!(value["price_cage_enabled"], true);
    value["price_cage_enabled"] = false.into();
    let config: GameConfig = serde_json::from_value(value.clone()).unwrap();
    config.validate().unwrap();
    assert_eq!(serde_json::to_value(config).unwrap(), value);
}

#[test]
fn price_cage_configuration_rejects_missing_or_non_boolean_values() {
    let mut value = serde_json::to_value(GameConfig::proposed_defaults()).unwrap();
    value.as_object_mut().unwrap().remove("price_cage_enabled");
    assert!(serde_json::from_value::<GameConfig>(value.clone()).is_err());
    value["price_cage_enabled"] = "false".into();
    assert!(serde_json::from_value::<GameConfig>(value).is_err());
}

#[test]
fn validate_rejects_negative_commission_minimum_from_public_fields() {
    let mut config = sample_config();
    config.commission_min = Money::from_cents(-1);
    assert!(matches!(
        config.validate(),
        Err(ConfigError::InvalidCommissionMinimum(_))
    ));
}

#[test]
fn a_share_transfer_fee_is_charged_to_both_sides_at_point_zero_one_per_mille() {
    let config = GameConfig::proposed_defaults();
    assert_eq!(
        config.transfer_fee(Money::from_cents(100_000)).unwrap(),
        Money::from_cents(1)
    );
}

#[test]
fn gameconfig_serde_roundtrip_preserves_all_fields() {
    let original = sample_config();
    let json = serde_json::to_string(&original).expect("serialize must succeed");
    let back: GameConfig = serde_json::from_str(&json).expect("deserialize must succeed");

    // f64 比率字段：bit-for-bit 相等（这些值均可精确表示）。
    assert!(
        (back.commission_rate - original.commission_rate).abs() == 0.0,
        "commission_rate changed: {} vs {}",
        back.commission_rate,
        original.commission_rate
    );
    assert!(
        (back.stamp_tax_rate - original.stamp_tax_rate).abs() == 0.0,
        "stamp_tax_rate changed"
    );
    assert!(
        (back.default_limit - original.default_limit).abs() == 0.0,
        "default_limit changed"
    );
    assert!(
        (back.st_limit - original.st_limit).abs() == 0.0,
        "st_limit changed"
    );

    // u32 字段：精确相等。
    assert_eq!(back.lot_size, original.lot_size, "lot_size changed");

    // Money 字段：定点，精确相等。
    assert_eq!(
        back.commission_min, original.commission_min,
        "commission_min changed"
    );
    assert_eq!(
        back.starting_cash, original.starting_cash,
        "starting_cash changed"
    );
}

#[test]
fn gameconfig_money_fields_serialize_as_decimal_cents_strings() {
    let cfg = sample_config();
    let json = serde_json::to_string(&cfg).expect("serialize must succeed");
    let value: serde_json::Value = serde_json::from_str(&json).expect("json must parse");

    let min = value
        .get("commission_min")
        .expect("commission_min key present");
    assert_eq!(
        min.as_str(),
        Some("500"),
        "commission_min must be a decimal cents string: {min}"
    );

    let cash = value
        .get("starting_cash")
        .expect("starting_cash key present");
    assert_eq!(
        cash.as_str(),
        Some("10000000"),
        "starting_cash must be a decimal cents string: {cash}"
    );
}

#[test]
fn gameconfig_money_fields_reject_numeric_cents_without_compatibility() {
    for field in ["commission_min", "starting_cash"] {
        let mut value = serde_json::to_value(sample_config()).unwrap();
        value[field] = serde_json::json!(500);
        assert!(
            serde_json::from_value::<GameConfig>(value).is_err(),
            "金额字段 {field} 必须拒绝数字格式"
        );
    }
}

// GameConfig::new(...) 构造即校验。
//
// 全合法字段 → Ok；任一非法字段 → 对应变体 Err。错误必须 fail loud，绝不静默 fallback。

#[test]
fn new_all_valid_returns_ok() {
    let cfg = GameConfig::new(
        0.00025,
        Money::from_cents(500),
        0.0005,
        0.10,
        0.05,
        true,
        100,
        Money::from_cents(10_000_000),
    )
    .expect("all-valid config must construct");
    assert_eq!(cfg.commission_rate, 0.00025);
    assert_eq!(cfg.lot_size, 100);
}

#[test]
fn new_commission_rate_negative_rejected() {
    let err = GameConfig::new(
        -0.1,
        Money::from_cents(500),
        0.0005,
        0.10,
        0.05,
        true,
        100,
        Money::from_cents(10_000_000),
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            ConfigError::InvalidRate {
                field: "commission_rate",
                ..
            }
        ),
        "expected InvalidRate commission_rate, got {err:?}"
    );
}

#[test]
fn new_commission_rate_nan_rejected() {
    let err = GameConfig::new(
        f64::NAN,
        Money::from_cents(500),
        0.0005,
        0.10,
        0.05,
        true,
        100,
        Money::from_cents(10_000_000),
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            ConfigError::InvalidRate {
                field: "commission_rate",
                ..
            }
        ),
        "expected InvalidRate commission_rate, got {err:?}"
    );
}

#[test]
fn new_commission_rate_positive_inf_rejected() {
    let err = GameConfig::new(
        f64::INFINITY,
        Money::from_cents(500),
        0.0005,
        0.10,
        0.05,
        true,
        100,
        Money::from_cents(10_000_000),
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            ConfigError::InvalidRate {
                field: "commission_rate",
                ..
            }
        ),
        "expected InvalidRate commission_rate, got {err:?}"
    );
}

#[test]
fn new_stamp_tax_rate_negative_rejected() {
    let err = GameConfig::new(
        0.00025,
        Money::from_cents(500),
        -0.001,
        0.10,
        0.05,
        true,
        100,
        Money::from_cents(10_000_000),
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            ConfigError::InvalidRate {
                field: "stamp_tax_rate",
                ..
            }
        ),
        "expected InvalidRate stamp_tax_rate, got {err:?}"
    );
}

#[test]
fn new_stamp_tax_rate_nan_rejected() {
    let err = GameConfig::new(
        0.00025,
        Money::from_cents(500),
        f64::NAN,
        0.10,
        0.05,
        true,
        100,
        Money::from_cents(10_000_000),
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            ConfigError::InvalidRate {
                field: "stamp_tax_rate",
                ..
            }
        ),
        "expected InvalidRate stamp_tax_rate, got {err:?}"
    );
}

#[test]
fn new_default_limit_zero_rejected() {
    let err = GameConfig::new(
        0.00025,
        Money::from_cents(500),
        0.0005,
        0.0,
        0.05,
        true,
        100,
        Money::from_cents(10_000_000),
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            ConfigError::InvalidLimit {
                field: "default_limit",
                ..
            }
        ),
        "expected InvalidLimit default_limit, got {err:?}"
    );
}

#[test]
fn new_default_limit_one_rejected() {
    let err = GameConfig::new(
        0.00025,
        Money::from_cents(500),
        0.0005,
        1.0,
        0.05,
        true,
        100,
        Money::from_cents(10_000_000),
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            ConfigError::InvalidLimit {
                field: "default_limit",
                ..
            }
        ),
        "expected InvalidLimit default_limit, got {err:?}"
    );
}

#[test]
fn new_default_limit_negative_rejected() {
    let err = GameConfig::new(
        0.00025,
        Money::from_cents(500),
        0.0005,
        -0.1,
        0.05,
        true,
        100,
        Money::from_cents(10_000_000),
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            ConfigError::InvalidLimit {
                field: "default_limit",
                ..
            }
        ),
        "expected InvalidLimit default_limit, got {err:?}"
    );
}

#[test]
fn new_default_limit_above_one_rejected() {
    let err = GameConfig::new(
        0.00025,
        Money::from_cents(500),
        0.0005,
        1.5,
        0.05,
        true,
        100,
        Money::from_cents(10_000_000),
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            ConfigError::InvalidLimit {
                field: "default_limit",
                ..
            }
        ),
        "expected InvalidLimit default_limit, got {err:?}"
    );
}

#[test]
fn new_st_limit_zero_rejected() {
    let err = GameConfig::new(
        0.00025,
        Money::from_cents(500),
        0.0005,
        0.10,
        0.0,
        true,
        100,
        Money::from_cents(10_000_000),
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            ConfigError::InvalidLimit {
                field: "st_limit",
                ..
            }
        ),
        "expected InvalidLimit st_limit, got {err:?}"
    );
}

#[test]
fn new_st_limit_one_rejected() {
    let err = GameConfig::new(
        0.00025,
        Money::from_cents(500),
        0.0005,
        0.10,
        1.0,
        true,
        100,
        Money::from_cents(10_000_000),
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            ConfigError::InvalidLimit {
                field: "st_limit",
                ..
            }
        ),
        "expected InvalidLimit st_limit, got {err:?}"
    );
}

#[test]
fn new_lot_size_zero_rejected() {
    let err = GameConfig::new(
        0.00025,
        Money::from_cents(500),
        0.0005,
        0.10,
        0.05,
        true,
        0,
        Money::from_cents(10_000_000),
    )
    .unwrap_err();
    assert!(
        matches!(err, ConfigError::InvalidLotSize(0)),
        "expected InvalidLotSize(0), got {err:?}"
    );
}

#[test]
fn new_non_a_share_lot_size_rejected() {
    let err = GameConfig::new(
        0.00025,
        Money::from_cents(500),
        0.0005,
        0.10,
        0.05,
        true,
        200,
        Money::from_cents(10_000_000),
    )
    .unwrap_err();
    assert!(
        matches!(err, ConfigError::InvalidLotSize(200)),
        "expected InvalidLotSize(200), got {err:?}"
    );
}

#[test]
fn new_negative_starting_cash_rejected() {
    let err = GameConfig::new(
        0.00025,
        Money::from_cents(500),
        0.0005,
        0.10,
        0.05,
        true,
        100,
        Money::from_cents(-1),
    )
    .unwrap_err();
    assert!(
        matches!(err, ConfigError::InvalidCash(_)),
        "expected InvalidCash, got {err:?}"
    );
}

// GameConfig::proposed_defaults() 的默认配置。
//
// 默认值逐字段断言；初始资金采用用户设定，两次调用必须相等。

#[test]
fn proposed_defaults_returns_ref_proposed_values() {
    let cfg = GameConfig::proposed_defaults();

    // 比率字段（f64）：与 ref 提议值 bit-for-bit 相等（这些值均可精确表示）。
    assert_eq!(cfg.commission_rate, 0.00025, "commission_rate mismatch");
    assert_eq!(cfg.stamp_tax_rate, 0.0005, "stamp_tax_rate mismatch");

    // 涨跌幅（f64）。
    assert_eq!(cfg.default_limit, 0.10, "default_limit mismatch");
    assert_eq!(cfg.st_limit, 0.10, "st_limit mismatch");

    // 一手股数（u32）。
    assert_eq!(cfg.lot_size, 100, "lot_size mismatch");

    // 金额字段（Money，定点 i64 分）：精确相等。
    assert_eq!(
        cfg.commission_min,
        Money::from_cents(500),
        "commission_min mismatch (期望 5.00 元 = 500 分)"
    );
    assert_eq!(
        cfg.starting_cash,
        Money::from_cents(1_000_000_000_000),
        "starting_cash mismatch (期望 100 亿元 = 1_000_000_000_000 分)"
    );
}

#[test]
fn proposed_defaults_is_stable_across_calls() {
    // 两次调用应返回相等配置（纯函数，无随机/全局状态）。
    let a = GameConfig::proposed_defaults();
    let b = GameConfig::proposed_defaults();
    assert_eq!(a.commission_rate, b.commission_rate);
    assert_eq!(a.stamp_tax_rate, b.stamp_tax_rate);
    assert_eq!(a.default_limit, b.default_limit);
    assert_eq!(a.st_limit, b.st_limit);
    assert_eq!(a.lot_size, b.lot_size);
    assert_eq!(a.commission_min, b.commission_min);
    assert_eq!(a.starting_cash, b.starting_cash);
}

// GameConfig::commission(amount) 的佣金边界。
//
// 佣金 = amount × commission_rate，但不得低于 commission_min（ref: 小额佣金触发 5 元下限）。
// 即 commission = max(amount.apply_rate(commission_rate), commission_min)。
// 使用 proposed_defaults() 的 config：commission_rate=0.00025，commission_min=500 分（5 元）。

#[test]
fn commission_small_amount_hits_floor_min() {
    // 小额成交额触发 floor：1120 元 = 112_000 分 × 0.00025 = 28 分，
    // 远小于 commission_min(500 分) → 取 max → 结果 == 500 分。
    let cfg = GameConfig::proposed_defaults();
    let amount = Money::from_cents(112_000); // 1120 元
    let commission = cfg
        .commission(amount)
        .expect("commission on valid amount must not error");
    assert_eq!(
        commission,
        Money::from_cents(500),
        "小额成交额佣金应触发 floor 取 commission_min (500 分)，实得 {commission:?}"
    );
}

#[test]
fn commission_large_amount_uses_rate() {
    // 大额走比率：40000 元 = 4_000_000 分 × 0.00025 = 1000 分（10 元），
    // > commission_min(500 分) → 不触发 floor → 结果 == 1000 分。
    let cfg = GameConfig::proposed_defaults();
    let amount = Money::from_cents(4_000_000); // 40000 元
    let commission = cfg
        .commission(amount)
        .expect("commission on valid amount must not error");
    assert_eq!(
        commission,
        Money::from_cents(1000),
        "大额成交额佣金应走比率 = 1000 分，不触发 floor，实得 {commission:?}"
    );
}

#[test]
fn commission_exact_floor_boundary_returns_min() {
    // 精确 floor 边界：20000 元 = 2_000_000 分 × 0.00025 = 500 分，
    // 恰等于 commission_min(500 分) → max 取 500 → 结果 == 500 分。
    let cfg = GameConfig::proposed_defaults();
    let amount = Money::from_cents(2_000_000); // 20000 元
    let commission = cfg
        .commission(amount)
        .expect("commission on valid amount must not error");
    assert_eq!(
        commission,
        Money::from_cents(500),
        "精确边界（比率结果恰 == commission_min）应返回 500 分，实得 {commission:?}"
    );
}

// GameConfig::stamp_tax(amount) 的印花税边界。
//
// 印花税 = amount × stamp_tax_rate，**无 floor**（ref: 印花税无下限，与 commission 行为不同）。
// 即 stamp_tax = amount.apply_rate(stamp_tax_rate)，直接透传。
// 使用 proposed_defaults() 的 config：stamp_tax_rate=0.0005。

#[test]
fn stamp_tax_large_amount_equals_rate_product() {
    // 大额走比率：10000 元 = 1_000_000 分 × 0.0005 = 500 分 → 结果 == 500 分（无 floor）。
    let cfg = GameConfig::proposed_defaults();
    let amount = Money::from_cents(1_000_000); // 10000 元
    let tax = cfg
        .stamp_tax(amount)
        .expect("stamp_tax on valid amount must not error");
    assert_eq!(
        tax,
        Money::from_cents(500),
        "大额印花税应走比率 = 500 分（无 floor），实得 {tax:?}"
    );
}

#[test]
fn stamp_tax_small_amount_not_zero_proves_no_floor() {
    // 小额成交额证明无 floor：1120 元 = 112_000 分 × 0.0005 = 56.0 → apply_rate 银行家舍入
    // → 结果按实际（56.0 → 56 分）。若 stamp_tax 误带 floor（如 commission 取 max(commission_min)），
    // 小额会被抬到 500 分；这里断言结果不为 0 且不等于 commission_min(500 分)，证明它「不 floor」。
    let cfg = GameConfig::proposed_defaults();
    let amount = Money::from_cents(112_000); // 1120 元
    let tax = cfg
        .stamp_tax(amount)
        .expect("stamp_tax on valid amount must not error");
    assert_ne!(
        tax,
        Money::ZERO,
        "小额印花税不应为 0（×0.0005 = 56 分量级），实得 {tax:?}"
    );
    assert_ne!(
        tax, cfg.commission_min,
        "小额印花税不应被 floor 抬到 commission_min(500 分)，证明无 floor，实得 {tax:?}"
    );
    // 实际数值：112_000 × 0.0005 = 56.0 → 银行家舍入 → 56 分。
    assert_eq!(
        tax,
        Money::from_cents(56),
        "1120 元 × 0.0005 = 56.0 → 银行家舍入 56 分，实得 {tax:?}"
    );
}

// crate root re-export 允许直接导入 GameConfig 与 ConfigError。
//
// lib.rs 应 `pub use config::{ConfigError, GameConfig}`，使下游无需写 engine::config:: 前缀。
// 本测试是 re-export 的守卫：若有人误删/改 lib.rs 的导出行，这里会编译失败（红）。

#[test]
fn config_and_configerror_reexported_from_crate_root() {
    use engine::{ConfigError, GameConfig};

    // 经 crate root 构造一份合法配置（用 proposed_defaults 的值，绕过 new 校验依赖更少）。
    let cfg = GameConfig {
        commission_rate: 0.00025,
        commission_min: Money::from_cents(500),
        stamp_tax_rate: 0.0005,
        default_limit: 0.10,
        st_limit: 0.10,
        price_cage_enabled: true,
        lot_size: 100,
        starting_cash: Money::from_cents(10_000_000),
        intraday_u_curve_enabled: false,
        strategy_mode: engine::StrategyMode::Real,
        simple_passive_only: false,
    };
    assert_eq!(
        cfg.lot_size, 100,
        "经 crate root 构造的 GameConfig 字段可读"
    );

    // ConfigError 也可经 crate root 构造（验证类型本身 re-export，非仅 GameConfig）。
    let err = ConfigError::InvalidLotSize(0);
    assert!(
        err.to_string().contains("0"),
        "ConfigError 经 crate root 可用"
    );
}

#[test]
fn strategy_mode_defaults_to_real_and_omits_the_old_wire_field() {
    let cfg = GameConfig::proposed_defaults();
    let bytes = serde_json::to_string(&cfg).unwrap();
    assert!(!bytes.contains("strategy_mode"));
    let mut wire = serde_json::from_str::<serde_json::Value>(&bytes).unwrap();
    let old = serde_json::from_value::<GameConfig>(wire.clone()).unwrap();
    assert_eq!(old.strategy_mode, engine::StrategyMode::Real);
    wire["strategy_mode"] = "real".into();
    let explicit = serde_json::from_value::<GameConfig>(wire).unwrap();
    assert_eq!(serde_json::to_string(&explicit).unwrap(), bytes);
}

#[test]
fn strategy_mode_simple_is_persisted_and_unknown_modes_fail() {
    let mut cfg = GameConfig::proposed_defaults();
    cfg.strategy_mode = engine::StrategyMode::Simple;
    let mut wire = serde_json::to_value(&cfg).unwrap();
    assert_eq!(wire["strategy_mode"], "simple");
    assert_eq!(
        serde_json::from_value::<GameConfig>(wire.clone()).unwrap(),
        cfg
    );
    for invalid in [
        serde_json::json!("Simple"),
        serde_json::json!(""),
        serde_json::Value::Null,
    ] {
        wire["strategy_mode"] = invalid;
        assert!(serde_json::from_value::<GameConfig>(wire.clone()).is_err());
    }
}

#[test]
fn simple_passive_only_is_explicit_and_rejected_in_real() {
    let config = GameConfig::proposed_defaults();
    let mut wire = serde_json::to_value(&config).unwrap();
    assert!(wire.get("simple_passive_only").is_none());
    wire["simple_passive_only"] = true.into();
    let real: GameConfig = serde_json::from_value(wire.clone()).unwrap();
    assert!(real
        .validate()
        .unwrap_err()
        .to_string()
        .contains("simple_passive_only"));
    wire["strategy_mode"] = "simple".into();
    let simple: GameConfig = serde_json::from_value(wire.clone()).unwrap();
    simple.validate().unwrap();
    assert_eq!(serde_json::to_value(&simple).unwrap(), wire);
    wire["simple_passive_only"] = false.into();
    let active: GameConfig = serde_json::from_value(wire.clone()).unwrap();
    assert!(serde_json::to_value(&active)
        .unwrap()
        .get("simple_passive_only")
        .is_none());
    for invalid in [serde_json::Value::Null, 1.into(), "false".into()] {
        wire["simple_passive_only"] = invalid;
        assert!(serde_json::from_value::<GameConfig>(wire.clone()).is_err());
    }
}
