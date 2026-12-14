# 错误处理哲学 (Error Handling)

> 这是项目最鲜明的工程立场：**错误必须显式可见，绝不静默吞掉。**
> 配套：[`principles.md`](principles.md) 原则 2。

---

## 0. 核心立场

> **一个会崩溃并告诉你为什么的程序，远好于一个不崩溃但行为错误的程序。**

对游戏尤其如此：静默 fallback 会导致——存档损坏、资金凭空消失、市场数据错乱、持仓数字对不上。
这些 bug 比"弹一个错误框"**严重得多**，而且极难定位。

因此本项目的默认策略是 **fail loud（大声报错）**，而不是 fail silent（静默兜底）。

## 1. 红线（禁止的做法）

运行镜像与日终存档边界使用以下数值错误；`context` 的单位与 engine 字段一致：

| 错误码 | 含义 | context |
| --- | --- | --- |
| 3018 `SAVE_TARGET_DAY_NOT_READY` | 最新成功日终候选的自然日不等于 `save_current_day` 请求日期；首次日结前也返回此错误 | 空 |
| 3020 `RUNTIME_SYNC_POLICY_VIOLATION` | `DayEnd` 策略拒绝日内 Player ingress，在登记 receipt 前返回 | `[1, runtime_tick, runtime_generation]` |

`save()` 无候选仍为 3015；`save_candidate` 的未知 key 与日期不符仍分别为 3016、3017。
这些只读请求不触发 flush 或自然日日结。会话已经 terminal 时，先返回保存的首个 fatal，
不把它改成 3015–3018。

`ProtocolSession::rollback` 返回 `Result<(), StepFatal>`。当前会话 terminal 时先原样返回首个 fatal；
健康但当前会话或 checkpoint 已有 runtime authority／镜像安装时，返回位置为
`ProtocolSession::rollback` 的显式拒绝，保留当前 live World、镜像与已发布事实。
该调用拒绝不把健康会话封成 terminal；checkpoint 只保存 serial 机械回放所需的私有值，
不能凭相同 tick 或 `mirror_origin` 代替尚未复制的 live World。

`end_civil_day_update_classified` 的 `CivilDayEndFailure` 随本次结果 move。
只有本次真实更正 prepare 的业务拒绝、且当前 Game 与内部 World 均健康时，
`recovery()` 才是 `CivilRecovery::CorrectionPrepareRejected`；callback 返回过去捕获的同一错误也为 `None`。
外持 driver 的 lease 不能证明 World 健康，因此保守返回 `None`，仍保留原 typed 错误与取消重试行为。
兼容入口 `end_civil_day_update`、`into_error` 及普通 `From<SessionError>` 均不保留恢复资格。

Server 与 Desktop actor 只消费本次 `CivilDayEndFailure` 的恢复资格，构造
`REPORT_CORRECTION_PREPARE_REJECTED`。其 `where` 分别为
`server.actor.prepare_civil_updates`、`desktop.actor.prepare_civil_updates`，
`recoverable` 为 `true`，`context` 含 `operation=endCivilDay` 及当前
`tick/seq/day/generation`，首层 cause 为 `REPORT_CORRECTION_REJECTED`。
普通 `HostFailure::civil`、同型 callback 错误与旧错误重放不能构造这个恢复合同。
Remote 与 Tauri 只对完整合法、当前 generation 的该合同保留取消坏更正和 civil 重试权限；
失败前的旧确认失效，已有首个 fatal 时迟到的该合同不能重新开放写入。

Host 先交付已成功打包的 `TickBatch`；每个成功 `CivilUpdate` 都先交付，再准备下一自然日。
Server 在下一日 prepare 前按精确 `SaveCandidateKey` 捕获并持久化候选；Desktop 立即交付，
Engine 保留内存候选，这不代表候选已持久化，后日 fatal 后普通 Save 也不能绕过健康门提取候选。
后续失败不撤回此前已交付或已持久化的成功前缀。
若首个 fatal 已使尚未打包的市场前缀无法通过健康门，错误显式列出未交付的
`tick_from/tick_to/seq_from/seq_to`，保留内存事实供诊断，不补造 snapshot。
普通 Save 与 `PlayerWorkingOrders`、`StockHistory`、`InitialAllocation` 在既有权限和
generation 校验后保留原首个 fatal；健康 Engine 的纯 Host fatal 仍沿既有拒绝路径处理。
WS 初始化及 Resync 发现 baseline 含 failure 时只发送 `HostFailure`，不先安装或发送健康 baseline。

3018 经 Server、Desktop 的既有 `SessionHandles::save` 错误转换及 WASM 的 `SessionError` 转换保留
`SAVE_TARGET_DAY_NOT_READY` 和中文原因。当前公开保存入口读取最新候选，没有目标自然日参数，
因此 UI 不能自然触发 3018；测试使用真实 `ProtocolSession::save_current_day` 错误验证这些转换，
不据此宣称 UI 已支持按目标自然日保存。

### ❌ 禁止：空 catch / 吞掉错误

```ts
// 坏：错误被吞，问题永远隐藏
try {
  saveGame(state);
} catch {
  // 什么也不做
}

// 坏：返回 null 把错误伪装成"正常空值"
function loadPrice(): number | null {
  try { return fetchPrice(); } catch { return null; }
}
```

### ❌ 禁止：用默认值掩盖异常

```ts
// 坏：如果 parsedPrice 是 NaN（解析失败），悄悄用 0 —— 资金凭空归零
const price = Number(json.price) ?? 0;
const price = isNaN(Number(json.price)) ? 0 : Number(json.price); // 同样坏：掩盖了"数据本不该是脏的"
```

### ❌ 禁止：catch 后只 `console.log`

```ts
// 坏：开发者看到了，用户看不到；问题被"记一笔"然后放任继续
catch (e) { console.error(e); }
```

## 2. 应该怎么做

### ✅ 抛出带丰富上下文的错误

```ts
// 好：带上"发生了什么 / 在哪 / 输入是什么 / 为什么"
throw new GameError({
  code: 'SAVE_CORRUPTED',
  message: '存档文件已损坏，无法读取持仓数据。',
  where: 'SaveModel.load',
  cause: err,
  context: { saveId, rawSnippet: raw.slice(0, 200) },
  // UI 据此渲染：标题、描述、可复现细节、上报按钮
});
```

### ✅ 让错误显式到达用户

- **UI 层必须渲染错误**，而不是让它在控制台里腐烂。
- 错误展示包含：**发生了什么**（人话）、**在哪发生的**、**用户能做什么**（重试 / 反馈 / 重新开始）、**可复现细节**（供反馈）。
- 见下方 §4 的错误展示契约。

### ✅ 用可辨识的结果类型表达"可预期的失败"

对于**业务上可预期**的失败（买入资金不足、停牌不能交易），不要用异常，用**显式的 Result 类型**：

```ts
type Result<T, E> = { ok: true; value: T } | { ok: false; error: E };

// 好：调用方被迫处理"买不起"这个分支，不会被静默吞掉
function buy(state, order): Result<TradeOutcome, TradeError> { ... }
```

> 区分两类失败：
> - **可预期的业务失败**（资金不足、停牌）→ Result 类型，调用方显式处理。
> - **不可预期的错误**（存档损坏、不变量被违反、NaN）→ 抛错 + UI 显式展示。

## 3. 何时可以 fallback（少数例外）

只有同时满足以下条件，才允许"失败时用默认值/降级"：

1. 失败是**真正非致命**的（如：某个可选的装饰性配置缺失）。
2. 默认值是**用户明显期望且无副作用**的。
3. **仍然记录/展示**这次降级（不让它完全静默）。

> 默认是**不 fallback**。要用 fallback 必须在 PR 里论证它满足上述三条。
> 这是"减少规避错误的 fallback"原则的落地。

## 4. 错误展示契约（面向 UI）

UI 收到一个错误时，至少要能渲染以下字段（来自错误对象）：

| 字段 | 用途 | 示例 |
|------|------|------|
| `code` | 机器可读的错误码，便于分类/搜索 | `SAVE_CORRUPTED` |
| `message` | 给用户的人话描述 | "存档已损坏，无法继续游戏。" |
| `where` | 发生位置（层 + 模块 + 函数） | `SaveModel.load` |
| `cause` | 原始错误（链式） | 解析异常对象 |
| `context` | 宿主提供的原始诊断信息 | saveId、输入片段 |
| `recoverable` | 是否可恢复 + 建议动作 | "可重试 / 可上报 / 需重启存档" |

**用户视角的目标**：当他点"反馈/上报"时，能一键复制一段**足够复现**的错误详情——
这正是本项目"方便反馈和修改"原则的落点。

测试版 Web 的错误页、Console 和复制反馈保留宿主传入的 context、cause 和调用栈。反馈可能包含本地路径、存档片段和账户信息，分享前请自行检查。页面记录的最后进度按交易日和日内游戏秒展示，seq 仅表示消息序号。日结回执记录已完成的交易日数，日内秒数不写入快速槽。协议和存档继续使用原有的累计 tick。

运行模式表示当前连接的宿主，错误来源表示现有证据能定位的报错层。连接中断不能直接归因于 Server 崩溃。原始异常没有调用栈时明确标注，不能用前端接收消息时的调用栈替代后端调用栈。

行情推进遇到 WASM_RUNTIME_TRAP 时，查看 stack 中的 WASM 函数和偏移、memoryBytes 以及主 Worker 的 tombstone。memoryBytes 表示共享线性内存的当前容量，不能单独证明内存耗尽。tombstone 缺席时无法据此推断 panic 原因。页面最后进度与 Rust 故障时最后提交的位置可能不同。

## 5. 输入校验（防御式编程的日常）

对所有**外部输入**，在边界处校验：

| 输入源 | 校验时机 | 失败处理 |
|--------|----------|----------|
| 用户输入（表单） | 提交时 + UI 即时反馈 | 字段级错误提示 |
| 存档文件 / LocalStorage | 读取时 schema 校验 | 抛 `SAVE_CORRUPTED` + UI 展示 |
| 网络响应 | 反序列化时校验 | 抛 `BAD_RESPONSE` + 可重试 |
| 命令行 / 配置 | 启动时校验 | 启动失败 + 明确原因 |

> 推荐用 schema 校验库（如 Zod）在边界做运行时校验。具体库以 ADR 为准。

## 6. 不变量与断言

核心逻辑里应显式声明**不变量**（如：现金 + 持仓市值 == 总资产），并用断言守护。

- 不变量被违反 = 程序进入未定义状态 → **立即抛错 + 展示**，不要试图"修复"它（修复本身就是掩盖）。
- 断言失败的信息要足够定位：哪个不变量、实际值、期望值。

## 7. 一句话总结

> **可预期的失败用 Result 显式表达；不可预期的错误抛出带上下文的异常并由 UI 展示给用户。
> 永远不在静默中 fallback。让错误成为改进的信号，而不是被掩埋的炸弹。**

### 公开目录身份失配

`engine::error::COMPANY_CATALOG_LISTED_STOCK_MISSING` 是公开身份故障的唯一数值码定义，
`context` 恰为 `[CompanyId]`。共同 `session::company_catalog_fault` 将
`CompanyCatalogViewError` 投影到该数值契约；三宿主沿既有 `HostFailure.context.fault`
传递，Web 共同 parser 严格校验并展示公司身份与 `StockCatalog` 失配原因。
恢复提交前的校验失败可以保留原会话；恢复已经替换实际会话后发生目录失败，必须停止新会话并重同步，
此前界面保留的旧 baseline 不代表 engine 已回滚。
