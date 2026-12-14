//! 新局可选功能的支持声明（2026-12-15）。
//!
//! 宿主在初始化时把本声明交给前端；前端设置菜单列出全部新局选项，并按本声明把不支持的选项
//! 禁用、显示原因。功能落地时只需改这里（以及对应守卫常量），前端会随宿主声明自动启用。
//!
//! 声明对象是 runtime authority 宿主（浏览器 WASM、Server、桌面端均经 RuntimeDriver 推进）。

use serde::Serialize;
use ts_rs::TS;

/// 单项功能的支持状态。不支持时必须给出可展示给玩家的原因，不允许空原因。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, TS)]
#[serde(tag = "status", rename_all = "camelCase")]
#[ts(export)]
pub enum FeatureSupport {
    Supported,
    Unsupported { reason: String },
}

impl FeatureSupport {
    fn unsupported(reason: &str) -> Self {
        Self::Unsupported {
            reason: reason.to_owned(),
        }
    }

    pub fn is_supported(&self) -> bool {
        matches!(self, Self::Supported)
    }
}

/// 新局设置中可由玩家选择的功能。字段名与 `SessionSetup` 对应概念保持一致。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, TS)]
#[ts(export)]
pub struct NewGameFeatureSupport {
    /// 公司系统 Simple 模式（`company_system = Simple`）。
    pub company_system_simple: FeatureSupport,
    /// 公司系统 Simulation 模式。
    pub company_system_simulation: FeatureSupport,
    /// 分红税务：简税（`FlatWithholding`）。
    pub dividend_tax_flat_withholding: FeatureSupport,
    /// 分红税务：大 A 方式（`AShareIndividual`）。
    pub dividend_tax_ashare_individual: FeatureSupport,
    /// 分红税务：不扣税（`Exempt`）。
    pub dividend_tax_exempt: FeatureSupport,
    /// 配股／增发（`rights_offering_enabled`）。
    pub rights_offering: FeatureSupport,
    /// 发行人回购（`issuer_repurchase_enabled`）。
    pub issuer_repurchase: FeatureSupport,
    /// 月度财报（`report_frequency = Monthly`）。
    pub monthly_reports: FeatureSupport,
}

/// runtime authority 下的配股结算是否已接通。为 false 时，开启配股的局会在日结时被
/// `SessionError::UnsupportedCapitalBoundary` 拒绝；接通后把它改为 true，守卫与前端声明同时放开。
pub const RUNTIME_RIGHTS_OFFERING_SETTLEMENT_SUPPORTED: bool = false;

/// 当前引擎对 runtime authority 宿主的新局功能声明。
pub fn new_game_feature_support() -> NewGameFeatureSupport {
    NewGameFeatureSupport {
        company_system_simple: FeatureSupport::Supported,
        company_system_simulation: FeatureSupport::unsupported("公司系统 Simulation 模式尚未实现"),
        dividend_tax_flat_withholding: FeatureSupport::Supported,
        dividend_tax_ashare_individual: FeatureSupport::Supported,
        dividend_tax_exempt: FeatureSupport::Supported,
        rights_offering: if RUNTIME_RIGHTS_OFFERING_SETTLEMENT_SUPPORTED {
            FeatureSupport::Supported
        } else {
            FeatureSupport::unsupported(
                "runtime 宿主的配股结算尚未接通（需要真实账户静点），开启后首个日结会被拒绝",
            )
        },
        issuer_repurchase: FeatureSupport::Supported,
        monthly_reports: FeatureSupport::Supported,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_features_always_carry_reason() {
        let support = new_game_feature_support();
        let all = [
            &support.company_system_simple,
            &support.company_system_simulation,
            &support.dividend_tax_flat_withholding,
            &support.dividend_tax_ashare_individual,
            &support.dividend_tax_exempt,
            &support.rights_offering,
            &support.issuer_repurchase,
            &support.monthly_reports,
        ];
        for feature in all {
            if let FeatureSupport::Unsupported { reason } = feature {
                assert!(!reason.trim().is_empty(), "不支持的功能必须给出原因");
            }
        }
    }

    #[test]
    fn rights_offering_follows_runtime_settlement_guard() {
        assert_eq!(
            new_game_feature_support().rights_offering.is_supported(),
            RUNTIME_RIGHTS_OFFERING_SETTLEMENT_SUPPORTED
        );
        assert!(!new_game_feature_support()
            .company_system_simulation
            .is_supported());
    }

    #[test]
    fn serializes_with_status_tag() {
        let json = serde_json::to_value(new_game_feature_support()).expect("序列化");
        assert_eq!(
            json["company_system_simple"],
            serde_json::json!({ "status": "supported" })
        );
        assert_eq!(json["company_system_simulation"]["status"], "unsupported");
        assert!(json["company_system_simulation"]["reason"]
            .as_str()
            .is_some());
    }
}
