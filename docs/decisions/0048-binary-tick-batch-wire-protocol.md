# ADR-0048: 高频 60Hz 行情与五档盘口紧凑二进制线协议

- **状态 (Status):** accepted
- **日期 (Date):** 2026-12-18
- **决策者 (Deciders):** msuad / Antigravity

## 上下文 (Context)

当前三端（Browser WASM Worker、Remote Server WebSocket、Desktop Tauri IPC）的 60Hz 实时行情热路径统一通过 JSON / `serde_wasm_bindgen` 传输 `TickBatch`（其中 `TickTimeseriesPayload` 携带全市场 `MarketSnap` 五档盘口、日内分时点、集合竞价点以及活跃/已闭合日 K）。

随着标的数、五档深度与倍速提高，文本/对象图序列化带来三项结构性开销：
1. **体积膨胀**：大量重复 JSON 键名与数字字符串（每帧数十至数百 KB）；
2. **跨界拷贝与 GC 压力**：WASM `serde_wasm_bindgen` 构造成千上万个 JS 临时对象，再经 `postMessage` Structured Clone 深拷贝到主线程；
3. **重复校验成本**：主线程须递归遍历整个对象树执行字段完整性与类型检查。

同时，项目对大 A 领域语义与防御式工程有不可妥协的红线：
- **金额无损精度（ADR-0031）**：`Money` 以 `i64` 分为单位，跨 JS 边界后仍须无损还原为规范十进制分字符串，禁止经 IEEE-754 `f64` 截断；
- **数值股票身份（ADR-0041）**：wire 使用 `StockId(u32)`；
- **零静默吞错**：任何截断、尾随垃圾字节、版本不匹配、未知枚举 tag 或非法数值范围必须显式报错，绝不静默回退或补默认值。

## 决策 (Decision)

引入**零外部依赖、显式版本化、小端序（Little-Endian）**的紧凑二进制线协议（`SMG1` v1），首先覆盖 60Hz 热路径占比最高的 `TickTimeseriesPayload` 与 `MarketSnap`，并按统一帧头预留 `TickBatch` 整批二进制演进空间：

### 1. 帧头与版本协商
- `magic: [u8; 4]` = `b"SMG1"`
- `version: u8` = `1`
- `kind: u8`：
  - `0x01` = `TickTimeseriesPayload`
  - `0x02` = `MarketSnap`
  - （预留 `0x03` = 完整 `TickBatch`）
- **严格完整消费**：解码结束时游标必须精确等于 `bytes.length`；存在任何未消费尾随字节或中途越界均视为 `PROTOCOL_MALFORMED` 显式报错。

### 2. 原语编码规则（全部 Little-Endian）
- `Money`: `i64`（8 字节有符号分值）；TS 侧通过 `DataView.getBigInt64(offset, true).toString()` 直接还原为 ADR-0031 规范十进制分字符串。
- `u64` 安全整数域（`tick`、`volume`、`matched_volume`、`imbalance`、`cumulative_volume`、`trade_count`、`local_event_index`）：`u64`（8 字节）；TS 侧经 `DataView.getBigUint64` 读取并显式校验 `<= Number.MAX_SAFE_INTEGER` 后转 `number`。
- `u64` 十进制字符串域（`turnover_cents`、`AccountId`）：`u64`（8 字节）；TS 侧经 `DataView.getBigUint64(offset, true).toString()` 还原为规范无符号十进制字符串。
- `Option<T>`：`u8` tag（`0x00 = None`，`0x01 = Some` 后跟 `T`；其余值显式报错）。
- `Vec<T>` / `BTreeMap<StockId, V>`：`u32` 元素计数后顺序排列；`BTreeMap` 按 `StockId` 升序编码，解码端显式校验键不重复。
- 枚举类型（`TradingPhase`、`AuctionPointKind`、`EntityTag`、`EventSource`）：显式固定 `u8` tag，拒绝未知 tag。

### 3. 零外部依赖、逻辑解耦与物理就近聚合
- **Rust 统一协议目录（`packages/engine/src/session/protocol/`）**：二进制编解码模块 `binary.rs` 与协议数据结构 `protocol.rs` 就近聚合同目录，逻辑上与引擎撮合核心彻底解耦（撮合与模拟核心零引用 `binary.rs`），供 `apps/web-wasm`、`apps/server` 及未来桌面传输适配器共享同一份编码实现，不引入 `postcard` 等第三方二进制库。
- **TS 统一协议目录（`apps/web/src/host/protocol/`）**：二进制解码器 `binary.ts` 与统一入口 `parse.ts`、数据结构 `stock-identity.ts` 就近聚合，开发者查阅传输形态与解析后结构无需跨包跳转。
- **分阶段落地**：
  1. **阶段 1（本 ADR 首批）**：落地 Rust 编解码器、TS `DataView` 解码器、Rust↔TS 跨端二进制 Golden 字节对拍测试与性能/体积基准，确保与既有 JSON 路径 100% 语义等价。
  2. **阶段 2**：WASM `market_publisher_take` 支持通过 Transferable `ArrayBuffer` 零拷贝投递二进制载荷；Server WebSocket 与 Tauri 2 IPC 通过显式版本协商（如 `observer_protocol = 3`）启用二进制帧。

## 备选方案 (Alternatives Considered)

- **方案 A：Rust 端使用 `postcard`，TS 端手写 `postcard` 解码器** — 优点是 Rust 侧只需 `#[derive(Serialize)]`；缺点是 `postcard` 依赖 varint/serde 内部布局细节，TS 侧没有官方同步库，结构体字段微调易产生隐蔽错位。不如显式版本号 + 定长小端 `DataView` 透明可控。
- **方案 B：Protobuf / FlatBuffers** — 优点是跨语言生态成熟；缺点是需引入 `.proto`/`.fbs` 工具链和代码生成步骤，与现有 Rust `ts-rs` 单一事实源并存增加维护复杂度。

## 后果 (Consequences)

- **正面：**
  - 60Hz 行情载荷体积大幅压缩（实测较 JSON 缩小约 48%–55%），解码零正则、零字符串键解析、零中间 JSON 对象图；
  - 为 WASM `Transferable ArrayBuffer` 零拷贝和 Server WS `Message::Binary` 铺平道路；
  - 100% 保持 ADR-0031 金额分精度与 ADR-0041 数值股票身份语义。
- **负面：**
  - 调整 `TickTimeseriesPayload` / `MarketSnap` 字段时需同步更新 Rust `binary.rs` 与 TS `binary.ts`（通过跨端 Golden 字节测试在 CI 强制守门）。
- **落地状态：**
  - 阶段 2 已在三端全部接入：`apps/web-wasm`（Worker `Uint8Array` Transferable 零拷贝）、`apps/server`（WebSocket `binary_ticks=true` + `Message::Binary`）、`apps/desktop/src-tauri`（`tauri::ipc::Channel<InvokeResponseBody>` 单通道有序传输，`TickBatch` 走 `InvokeResponseBody::Raw`、日终与缺口走 `InvokeResponseBody::Json`）。

## 关联 (Related)

- 关联 ADR：[ADR-0010](0010-unified-host-protocol-and-local-refresh.md)、[ADR-0031](0031-money-decimal-cents-wire.md)、[ADR-0041](0041-stock-numeric-identity.md)
