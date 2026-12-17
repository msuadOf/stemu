# 异步协议 TLA+ 形式化模型检验

本目录存放前端与宿主核心异步状态机的 **TLA+ 形式化规约**，用于通过 TLC 模型检验器穷举所有异步事件交错（interleaving），在写代码前和改协议时消灭“竞态漏清理 / 僵尸状态 / 旧请求覆盖新请求”类 Bug。

> **零运行时开销**：所有 `.tla` / `.cfg` 与检验脚本仅在开发和测试期运行，不会进入浏览器 WASM、前端构建产物或服务端二进制。

## 模型清单

| 模型文件 | 对应实现 | 验证的核心性质 |
| --- | --- | --- |
| `QuickTradingReservation.tla` | `apps/web/src/app/quick-trading.ts` | **Safety**：静止态（无在途下单）绝不残留历史或回退前僵尸预占；**Liveness**：历史预占在请求结算与 tick 推进下必然清理。附 `QuickTradingReservationBuggy.cfg` 验证 TLC 能复现旧版 38.86 亿元僵尸预占反例。 |
| `PagesEngineLoader.tla` | `apps/web/src/host/pages-engine.ts` | **Safety**：重试发起新代际下载后，旧代际延迟失败/完成绝不能覆盖新代际的 `phase` 或 `preparedFailed`；**Liveness**：在途尝试必然结算。附 `PagesEngineLoaderBuggy.cfg` 验证 TLC 能复现旧版无代际令牌时的覆盖反例。 |

## 运行方式

需要本机已安装 Java（JDK 17+）。运行脚本会自动校验（必要时下载）官方锁定版本的 `tla2tools.jar`（v1.8.0，SHA256 校验），并用 `-workers auto` 多核并行检验：

```bash
pnpm verify:tla
# 或直接执行：
node scripts/verify/run-tla-models.mjs
```

## 与 TypeScript 实现的一致性

每个 TLA+ 模型都在前端 Vitest 中配有对应的**确定性交错测试**（例如 `apps/web/src/app/quick-trading-interleaving.test.ts` 与 `apps/web/src/host/pages-engine.test.ts`），把 TLA+ 穷举出的关键交错路径直接跑在真实 TypeScript 实现上，防止规约与代码漂移。
