# ADR-0051　个股市场的 NPC 交易策略模式

用户决定提供两种模式。本分支实现 engine 原型，尚未作为默认玩法发布。

## 选择与兼容

每局由 `SessionSetup.config.strategy_mode` 选定一次。缺省及显式 `"real"` 都选择
`StrategyMode::Real`，序列化时省略默认值。旧档无需升级。选择 `"simple"` 必须使用个股，
不配置游资账户或非零游资权重，关闭 ETF、平准基金、企业系统和集团。配置不符时明确报错，
禁止为切换模式自动删除账户或搬动资产。允许仅剩单类 NPC 的边界局，但无法保证双边报价或成交。
沿用 [ADR-0025](0025-day-end-only-persistence.md) 的存档边界。没有盘中切换和浏览器新局选项。

## 边界

`strategy/mode.rs` 定义枚举，`strategy/real/` 重导出既有入口，`strategy/simple/` 只规划意向。
`GroupState::run_round` 在首轮决策时选择入口。Real 保留原有调度、观察、信念链、个人计划和续行。
Simple 复用账户和持久化结构，停用 Real 的注意力候选调度，使用每拍独立的抽样流。
保留个人态是为了共用初始化、回执和恢复协议，不能据此认为 Simple 已消除全部拟真模型开销。

Simple 以分组前的真实身份名册分配报价，玩家不进入抽样。组内查询本人在途委托、可用现金与
可卖股份，生成 `Pending`，沿用同一预扣、撤单、回滚、分段发送、撮合、交割和日终通道。
完成撤单前不使用其冻结资产。盘口完全来自真实在簿余量，只有真实成交才改变成交价。
`OperationSource::SimpleNpc` 记录角色与当拍观察，不伪造 Real 的计划或决策编号。

## 限制

两种模式不改变交易制度。Simple 的报价距离、数量、观察频率与试仓行为都是游戏假设，
详见[交易规则的 NPC 策略选择](../trading-rules.md#npc-策略选择)。本次不改变
[ADR-0050](0050-optional-market-pre-simulation.md) 的初始化选项。
