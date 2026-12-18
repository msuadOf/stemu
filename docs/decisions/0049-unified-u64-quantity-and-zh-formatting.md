# ADR-0049：全引擎 64 位数量类型（`Shares`）与共享中文量级格式化（`CompactZhQuantity`）

- **状态：** 已采纳（Accepted）
- **日期：** 2026-12-18

## 背景 (Context)

1. 金额已按 [ADR-0031](0031-money-decimal-cents-wire.md) 采用 64 位定点分值 `Money(i64)`，在长周期模拟与高资金模式下可自然达到万亿级；
2. 历史上股数/份额/委买委卖量等字段散落使用 `u32`（上限 `4,294,967,295` ≈ 42.94 亿），在极端行情或大资金规模下容易撞顶溢出（例如 ETF 托管份额在 42.94 亿份处卡死做市商扩容）；
3. 金额、股数、份数、手数、总市值、成交额在前端与未来原生桌面端（`stock_tycoon`）展示时，均遵循同一套中国大陆金融终端的中文量级缩写规则（`万` / `亿` / `万亿`），需要一份跨端一致、无浮点精度漂移的共享格式化规范。

## 决策 (Decision)

1. **强类型分离、底层统一 64 位**：
   - `Money(i64)`：金额/股价（单位：分，有符号，支持盈亏负值），继续遵守 ADR-0031；
   - `Shares(u64)`：股数/份数（无符号，wire 层受 `js_safe_u64::MAX = 9_007_199_254_740_991` ≈ 9,007 万亿保护，零精度损失），防止金额与股数混算。
2. **统一中文量级格式化 trait（Rust 与 TS 对称）**：
   - Rust 侧在 `packages/engine/src/quantity.rs` 提供 `pub trait CompactZhQuantity`，统一为 `Money`、`Shares`、`u64`、`i64` 实现：
     - 纯定点 `i128` / `u128` 运算，避免超大数浮点精度漂移；
     - 统一四档量级：`< 1万` 原值显示、`>= 1万` 显示 `X.XX万`、`>= 1亿` 显示 `X.XX亿`、`>= 1万亿` 显示 `X.XX万亿`（保留符号与单位后缀，例如 `6.25万亿元`、`43.90亿份`、`18.53万手`）。
   - Web/TS 侧在 `apps/web/src/utils/format-compact-zh.ts` 提供与 Rust 逐字符一致的 `formatCompactZhNumber` / `formatCompactZhShares` / `formatCompactZhLots` / `formatCompactZhYuan`。
3. **分阶段替换存量 `u32` 数量字段（避免单次超大 diff 破坏存档与契约）**：
   - **阶段 0（已完成，PR #62）**：ETF 托管 `issued_shares`、`locked_constituents`、`substituted_constituents`、`EtfMarketView.issued_shares`、`ContinuousPoint.etf_issued_shares`（含 SMG1 v1 二进制协议）已升为 `u64`；
   - **阶段 1（已完成，PR #63）**：落地 `packages/engine/src/quantity.rs`（`Shares(u64)` + `CompactZhQuantity`）与 `apps/web/src/utils/format-compact-zh.ts` 及跨端逐字符一致性单测；
   - **阶段 2a（已完成，PR #64）**：ETF 与平准基金模块（`EtfMarketConfig`、`EtfMarketMakerState`、`EtfMarketView`、`PcfComponent`、`EtfCustodyVault`、`StabilizationFundConfig`、`StabilizationState`、`StabilizationFundView`）剩余数量字段全部升为 `u64`，前端 ETF F10 与平准基金面板接入 `formatCompactZhInteger`；
   - **阶段 2b（已完成）**：核心 `Account`/`Position`、`OrderBook`/`Order`/`Trade`、`StockSpec.float_shares`、`Money::mul_shares`、`Strategy`/`Intent`、`Plans`、`Session` 与 `Runtime`（`GroupAccount`/`DeskOrder`/`DeskIn`/`FillFact`/`WorldSetup`）全链路数量字段统一迁移至 `u64`（JSON wire 经 `js_safe_u64` 保护，完全向后兼容旧存档，TS 契约保持 `number`）。

## 后果 (Consequences)

- **正面**：
  - 彻底消除 42.94 亿 `u32::MAX` 隐形上限风险；
  - 开源三端（Web / Server / Tauri）与闭源原生游戏版（`stock_tycoon`）共享同一套 64 位数量类型与中文量级展示规则。
- **负面**：
  - 阶段 2 迁移 `Position`/`Order`/`StockSpec` 时涉及较多测试夹具签名更新，须按独立 PR 严格回归。

## 关联 (Related)

- [ADR-0031](0031-money-decimal-cents-wire.md)（`Money` 定点分值线协议）
- [ADR-0048](0048-binary-tick-batch-wire-protocol.md)（SMG1 v1 二进制线协议）
