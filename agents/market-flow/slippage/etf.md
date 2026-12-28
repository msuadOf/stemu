# ETF 申赎、机构挂单与逐笔校准的边界

基于 5b31fabf，2026-12-28 核对。只研究境内宽基股票 ETF 和成份 A 股。未调整交易制度、资产初始化规则或生产报价。本轮常规行情不能用来估计 ETF 对股票流动性的贡献。

## 代码能证明什么

- [常规市场配置](../../market-emergence/setup.rs) 的 etf_market 和 stabilization_fund 均为空。[行情探针](../../market-emergence/probe.rs) 明确断言未开启 ETF，[逐笔导出](../../../packages/engine/examples/intraday_trace.rs) 也使用同一配置。使用不同篮子时，初始流通库存与参与者机会集都会变化。直接拿启用与关闭 ETF 的两组结果相减，不能把差额全算给报价行为。
- [EtfMarketMaker](../../../packages/engine/src/etf/market_maker.rs) 是基金申赎通道的代码名，初始自有资金和库存均为零。[控制器](../../../packages/engine/src/session/etf_controller.rs) 在开盘集合竞价申报期和连续竞价读取公开盘口，按实际折溢价、库存、PCF 缺口及可用现金产生指令。溢价扩容后，compute_pass_through_constituent_buys 按代管现金的 95% 分配预算并按买入价格笼子上沿积极报价。该路径可能消耗卖方深度。先区分主动成交与改善本方最优报价，再谈贡献。
- 开启 ETF 的下一组实验可保持同样的申赎流与初始账户，只改变成份股补库的报价选择，观察等待带来的跟踪偏差、剩余可用现金、欠补股数、成交率与实际成本。不改变 PCF 和库存守恒。普通机构依据自己的交易计划和排队收益改善报价。散户依据各自资金和交易动机参与。按实际受理、维持和成交分类计数，不预设各类账户的比例，也不赋予任何人无限库存或逐档填单任务。

## 交易所依据

- [上交所交易规则](https://www.sse.com.cn/lawandrules/sselawsrules2025/stocks/exchange/c/c_20260424_10816482.shtml)和[深交所交易规则](https://docs.static.szse.cn/www/lawrules/rule/trade/current/W020260424690713155663.pdf)均自 2026-07-06 施行。两所第 3.1.4、3.1.5 条区分回转交易品种，普通境内股票 ETF 的二级市场买入不属于列举的当日回转品种。第 3.3.11 条载明 A 股最小申报价格变动 0.01 元、基金 0.001 元。游戏 ETF 仍按分报价，见[已登记简化](../../../docs/trading-rules.md)。实盘比较需保留原始价格精度。
- [上交所 ETF 实施细则](https://www.sse.com.cn/lawandrules/sselawsrules2025/fund/trading/c/c_20250606_10781071.shtml)自 2020-12-04 施行。第二十二条区分沪市指数或跨市场指数 ETF 的申购、买入、赎回与卖出。不能将申赎取得证券可卖扩展为普通股票当日买卖。此处未核对深交所各类 ETF 一级市场的特殊规定，不将沪市条款套用到深市。
- [上交所上市基金做市交易业务指引](https://www.sse.com.cn/lawandrules/sselawsrules2025/fund/trading/c/c_20260130_10807555.shtml)自 2026-03-30 施行。第三、十七、十八条分别涉及基金做市对象、自有资金及报价义务指标。交易所约定服务的是基金份额，不能据此推出每只成份股的双边义务。游戏的零自有资金通道不能充当此类独立做市商。

## 逐笔校准

仓库受版本管理的数据中未找到带授权与字段说明的沪深实盘逐笔订单和成交样本。可核对公开产品和协议，但未取得历史实盘数据，不能报告真实市场的价差分位数或机构占比。

- [上证信息 Level-2](https://www.sseinfo.com/services/assortment/level2/)列有十档价量、笔数、最优档前 50 笔委托量及逐笔成交。若样本只有定时快照，价差、档位缺口可按相同采样频率比较，不能从两张快照恢复每笔订单的真实排队时间。
- [深交所 Binary 行情数据接口规范 Ver1.17](https://www.szse.cn/marketServices/technicalservice/interface/P020250328368568358456.pdf)第 4.5.5 和 4.5.6 节包含集中竞价逐笔委托 300192、逐笔成交 300191 及撤销标记。按交易日、频道和记录号做唯一性与缺记录检查，区分成交和撤销，保留买卖委托索引。实际导入需匹配数据日期所用版本。公开协议不提供投资者真实身份，不能用单笔大小代替账户分类。
- 连续竞价单列，集合竞价不得按主动方向统计。按[ADR-0042](../../../docs/decisions/0042-trade-maker-taker-leg-semantics.md)，Trade 的 maker 和 taker 分别表示卖腿和买腿。实际主动方向读 Execution.side。以买单为例，原买一 10.00、卖一 10.10、改挂 10.01 时，本方报价改善 0.01 元。若按 10.10 预期买入且实际成交均价也是 10.10，以该预期为基准的滑点为零。报价改善、相对中间价的执行成本、相对预期价格的成交偏差须分别计算。卖单方向取反。未成交余量单列，不把等待期间的价格变动计为已成交滑点。
- 当前 [intraday_trace](../../../packages/engine/examples/intraday_trace.rs) 的 Execution.before 保留撮合时盘口，不能反推决策时盘口。应为每笔决策额外记录观察时刻、当时买一卖一和数量、拟交易数量、实际提交限价及预期成交均价，再对齐撤单、部分成交和日终未成交量。若可见深度不足，只对可估计部分报告预期价格，余量标为未知。

## 开启 ETF 的独立短测

[etf_probe.rs](etf_probe.rs) 复用小市场配置，只保留 600101 和 002156 两只股票，新增各占 50% 权重的游戏 ETF。代码 510300 仅用于测试，不复制真实基金篮子。种子 42，500 散户、25 机构、6 游资，关闭平准基金、公司系统和价格笼子。两个会话均给玩家相同的 5 亿元测试起始资金。申赎通道开局现金和自有库存均核为零。两组在第 16 拍后分叉，一组无人干预，另一组仅由玩家向 ETF 订单簿提交 10 笔每笔 100 万份的 Highest 买单。未直接向基金或股票账户补充现金或库存。

第 17 至 56 拍每拍一分钟。检查以专户持有股票加托管实物锁仓为准，专户内部转移会抵消，现金替代和未补缺口都不算股票。每拍对完整账户名册验证每只成份股的流通盘守恒及全体 ETF 持仓与已发行份额一致。数字来自 5b31fabf 生产代码。

| 观测量 | 分叉前 | 自然交易末值 | ETF 买入组末值 |
|---|---:|---:|---:|
| 已发行 ETF 份额 | 20,020,000 | 20,260,000 | 29,724,000 |
| 600101 专户加托管股数 | 3,500,000 | 3,545,000 | 3,904,900 |
| 002156 专户加托管股数 | 1,500,000 | 1,519,300 | 1,885,500 |

玩家在买入组最终持有 10,000,000 份。两个成份股的实物净增加分别比自然组多 359,900 和 366,200 股。这说明在 ETF 的买方需求下，真实股票补库路径可运行。这个单种子压力场景未测量股票买卖价差缩窄或稳定报价，不能据此推算常态市场的 ETF 贡献比例。另复跑 [etf_conservation.rs](../../../packages/engine/tests/etf_conservation.rs) 中大额买入和零现金扩缩容两个现有集成测试，均通过。

在仓库根目录复跑短测，使用独立 Cargo 产物目录。构建前记录 12 路并发，运行时两个独立会话并行。下列命令适用于 Bash。

```bash
set -eu
export CARGO_TARGET_DIR="$(mktemp -d)"
timeout -k 2 290 cargo build --locked --profile smoke -p engine -j12
lib="$CARGO_TARGET_DIR/smoke"
timeout 9 rustc --edition 2021 --test -Ccodegen-units=12 -Ldependency="$lib/deps" \
  --extern engine="$lib/libengine.rlib" agents/market-flow/slippage/etf_probe.rs \
  -o "$CARGO_TARGET_DIR/etf-probe"
timeout 9 "$CARGO_TARGET_DIR/etf-probe" --test-threads=4 --nocapture
```
