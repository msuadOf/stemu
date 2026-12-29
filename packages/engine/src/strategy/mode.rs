/// 整局统一的 NPC 策略模式。在新局装配时确定，日终存档沿用该选择。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS,
)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum StrategyMode {
    /// 既有多风格策略，兼容未指定模式的配置与旧档。
    #[default]
    Real,
    /// 机构和散户在真实账户约束下参与个股交易。
    Simple,
}

impl StrategyMode {
    pub(crate) fn is_real(&self) -> bool {
        matches!(self, Self::Real)
    }
}
