# 大散户逐拍诊断复验

研究夹具只在每进程一局的 Real 五股连续局使用。分析对象固定为首拍之前 500 户散户按可用现金降序排列的前 50 户，同额按账户 ID 升序。此口径描述开局现金较多的人，不等价于持仓市值、交易经验或成交量较大的账户。没有按事后的买卖结果筛人。

## 复跑

[retail.patch](retail.patch) 由本轮研究编译步骤应用一次。开局前由 R20 探针根据 R29_TRACE=1 登记身份，不改变调度、决策输入或随机数。未启用时不输出。每个账户只读取本人的策略状态，报价阶段在组内同线程使用临时标记，进入下一次报价前清空。该标记只做诊断，不回传给交易者。engine 和 probe 其他补丁及模式组合见[上级研究目录](../)。诊断必须与本轮其余补丁一同在临时工作树复验，不能当作正式运行时状态管理。

先按本轮步骤重放并复算各组窗口。每组输入位于缓存目录的 base、stress、trial 各自 trace 目录，使用 2001.log、2001.minute 和 windows.csv。base 是 main 的行为，stress 是 R28 B，trial 为本轮候选。同一初始种子在不同版本中可产生不同的缺档集合，不把不同时间的窗口作配对因果推断。从本目录运行以下命令，输出目录必须尚未创建。

```bash
set -eu
export R=/data2/home/baiyifan/.cache/stock_market_game/astra-r29
export TMPDIR="$R/retail-tmp"
mkdir -p "$TMPDIR"
timeout -k1 9 bash -ec '/usr/bin/python3 -B -m unittest test_retail & a=$!; ruff check --no-cache . & b=$!; ruff format --check --no-cache . & c=$!; wait "$a"; wait "$b"; wait "$c"'
flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B retail.py "$R" "$R/retail-check" base stress trial
```

## 数据与守恒

- R29C 记录散户 ID、开局可用现金（分）、名次。R29D 在每拍第一轮筛选前记录绝对拍、账户、next_due 和 RetailStyle。R29A 记录到期后原有 evaluate_attention 的观察标志。核验每个连续竞价拍都有 50 条独立调度记录，到期和观察事件一一对应，真正观察和最终决策一一对应。未找到日志不能解释为未到期。
- R29R 记录绝对拍、账户、最终目标证券下标、动作、原因、目标增减股数、允许执行增减股数、可用现金（分）、同股已有在途、撤单标志、意图笔数、报价受阻标记及五股个人分析评分。X 为该股没有进入 assessments，I 为 InsufficientInformation，数值为 SignalScore。评分是多信号综合，不能视作估值本身，未取得评分也不禁止其他渠道决策。
- O 的 N 表示真实 Submitted，可能同拍被拒，不能当作入簿或成交。将选中 50 户的各笔买入申报追溯至其同拍同股的正向可执行目标，允许一条判断产生两笔委托。缺档窗口由每股每拍末缺买一、无新买申报且该拍成交量为零确定。用 Y 判断是否出现学习前的正数做 T 候选以及学习后是否仍有正量，与本轮主表的 window 逐键复核。该阶段标签描述机构做 T，散户归因另算。
- summary.csv 以每个账户对每个待解释股票分钟的一次观察机会为单位。某拍多股缺档，同一决策对不同股票分别核对。每种 window 分 all、style、code 和 owner 四个独立维度，四个维度不能相加。minutes.csv 的单位为股票分钟，一个窗口只计一次。reasons.csv 只统计观察后的最终决策，按阶段、DecisionReason、PositionAction 和目标股票的评分状态拆分。other 行中的决策理由属于最终选中的另一只股票。contrast.csv 在同一股、同一天都存在 upstream 和三类静默窗口以外的连续竞价拍时，分别计分钟数和人次。没有可比拍的股票日只排除出这张对照表。各版本完整逐拍明细保存在缓存输出目录的同名 csv.gz 中。

## 互斥阶段

| 字段 | 事实 |
|---|---|
| not_due | 绝对拍尚早于 next_due |
| attention_skip | 已到期，本次注意力抽样未观察 |
| no_target / other | 最终无目标或最终选择另一只股票 |
| wait / sell | 本股目标增减为零或为负，负数包含受 T+1 约束的卖出意愿 |
| ineligible | 想增持但可执行增量为零 |
| cancel / keep | 想增持但同股已有在途，本拍只撤或保留 |
| floor / cross | 拟被动价低于下限或会直接吃掉卖一。若两者同时满足，先记 floor |
| ceiling | 耐心买入的个人上限低于下限 |
| lot / funds | 拟买切片不足一手，或可用现金无法覆盖一手及费用 |
| intent_only / submitted | 已形成可执行报价但无 Submitted，或实际有新买申报 |

以上阶段互斥，合计为 count。observed、selected、desired_buy 是逐层子集。positive、flat、negative、insufficient、absent 只统计观察，合计为 observed。positive_other 是对待解释股票有正分但最终选择其他股票或无目标。minutes.csv 中 no_observer 为 50 户均未观察，no_selection 为有人观察但没人选中本股，no_buy 为有人选中但无人愿意增持，blocked 为已有增持目标却仍无新买申报。

普通调仓到达抽样未过、止盈顾虑、对接飞刀的顾虑和部分风格信号不足都可能生成 NoSignal。日志只能确认该最终原因，不反推具体随机抽样。判断动作、执行资格、已有委托与费用约束均沿用引擎原语义，不改交易制度、费用或撮合。

## 初选复核

额外在已经插入 retail.patch 的 base 和 stress 两组上应用 [detail.patch](detail.patch)，在 decide_retail_position_inner 调用之前重置线程内标记，返回后记录 R29F。字段依次为绝对拍、账户、初选证券、初选动作、初选原因和分支。先核对每一条初选都有对应的最终决策，再按拍和账户核对追加诊断前后的 R29R 原文完全一致。最后只取上游窗口的观察人次。初选指个人综合评分修订前的 PositionDecision，此时已处理体验信心等条件。

NoSignal 的分支分为没有可选证券 empty、未具备 30 分钟路径且未通过调仓到达抽样 arrival_short、已有路径但未通过到达抽样 arrival、担心卖飞 fly、担心接飞刀 knife 和其余风格判定 style。这里只按真实执行路径区分，未再拆分 style 内部的行情阈值和个人抽样。R29F 的 style 在其他原因中只表示未走这些 NoSignal 路径。trial 只有第一版探针。

```bash
timeout -k1 9 bash -ec '/usr/bin/python3 -B -m unittest test_retail test_detail & a=$!; ruff check --no-cache . & b=$!; ruff format --check --no-cache . & c=$!; wait "$a"; wait "$b"; wait "$c"'
flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B detail.py "$R" "$R/retail-tmp/detail.csv"
```

追加核对的 detail.csv 中 initial_here 和 final_here 表示初选和最终目标是否为待解释股票，1 为是，0 为否。可分别按初选和最终原因求和，不能将两次判断加总为两次观察。

## 从撤单到再入场

[follow.py](follow.py) 只跟踪 upstream 中本股目标增持、当拍先撤单的机会。若前次或后次挂了多笔同方向订单，按申报拍合并。取当日同户同股最近一次原申报，核对原方向与当时的可执行增减一致。再查当天下一次选中该股的决定和第一次重新申报买单的时间，二者可以不同。按 O 中买入腿的账户、股票和原申报拍加总该批实成，既不计此前旧单的迟到成交，也不跨日配对。仅有原单方向证据，未区分原始订单号或将发出撤单请求记作撤单完成。不同撤单可能共用后续一次申报，不能把逐行股数直接加总为全市场实成。

```bash
timeout -k1 9 bash -ec '/usr/bin/python3 -B -m unittest test_retail test_detail test_follow & a=$!; ruff check --no-cache . & b=$!; ruff format --check --no-cache . & c=$!; wait "$a"; wait "$b"; wait "$c"'
timeout -k1 9 /usr/bin/python3 -B follow.py "$R" "$R/retail-tmp/revisit.csv"
```
