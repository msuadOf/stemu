# 散户买方从观察到申报的逐日诊断

[探针](funnel.rs) 沿用 [horizon](../market-emergence/setup.rs) 的 500 散户分钟配置。只读取每拍发布结果。基线 `28a9e59b` 的 [45 个股票日](funnel.csv) 用 seed 42、7、89 各跑 3 个交易日。普通输出和加跟踪参数后重跑的 CSV 字节相同，逐日分股分方向的散户 Submitted 与该版本归档 JSONL 逐笔归并结果一致，共 11,066 笔。

| seed | 日期 | 股票 | 检查人数 / 次数 | 选中 | 选中并有买意 | 买单受理 |
|---|---|---|---:|---:|---:|---:|
| 42 | 2030-01-02 | 600101 | 224 / 3518 | 795 | 41 | 25 |
| 42 | 2030-01-03 | 600101 | 266 / 4567 | 415 | 4 | 1 |
| 42 | 2030-01-04 | 600101 | 275 / 4479 | 336 | 1 | 0 |
| 89 | 2030-01-03 | 600101 | 261 / 4767 | 659 | 5 | 0 |
| 7 | 2030-01-04 | 600101 | 269 / 4701 | 1157 | 105 | 57 |

seed 42 第 3 日，500 人开盘现金均覆盖昨收一手含费，202 人持股。5,169 次决策中 4,479 次检查含该股，其中 144 次最终想买其他股票。选中的 336 次里 243 次为 Hold.NoSignal 或 Watch.NoSignal，63 次 Reduce.PersonalAnalysis，17 次 Watch.PersonalAnalysis。唯一次买入决策在第 29 拍，账户 30 的 TryBuy.InsufficientHistory 目标和可执行差额均为 20,700 股。两次 Rejected 与 Aborted 是第 12、13 拍的账户 136、157，均为 PreOpen 的 AuctionOrderEntryClosed。不能把这两次拒单归给第 29 拍的买方。

## GDB 现场

在 [retail_price_choice](../../packages/engine/src/strategy/zi_noise.rs) 的被动买入报价检查处读取局部变量。两例均已进入实际申报路径，未出现同股工作单复核。单位为分、股。

| seed / 全局拍 / 账户 | 可用现金 | 目标股数 | 买一 | 卖一 | 参考价 | 等待距离 | 等待买价 |
|---|---:|---:|---|---:|---:|---:|---:|
| 42 / 539 / 30 | 106696484 | 20700 | 空 | 1072 | 1088 | 6 | 1082 |
| 89 / 283 / 345 | 98832516 | 15600 | 空 | 1087 | 1112 | 3 | 1109 |

两个样本都没有买一。按旧观察价计算的等待买价已高于卖一，保护被动意愿的检查返回 None，决策没有生成委托。这里同时存在很少形成最终买意、已经形成的买意在报价层放弃两个环节。单独修复其中之一无法保证自然成交。以上结论只覆盖所列案例。

## 复现

在基线源码工作树中使用与源码一致的引擎。探针及断点脚本也可从本次提交所在目录按绝对路径引用。需要 `simulation-diagnostics` 和带 Python 的 GDB。普通汇总可去掉最后两个编译参数 `-Cdebuginfo=2 -Copt-level=0`，GDB 用例则需保留。只为调试生成有符号版本，无需修改仓库配置。

```bash
set -euo pipefail
export out="$(mktemp -d)"
export CARGO_TARGET_DIR="$out/target"
export src="$PWD/agents/market-microstructure"
RUSTC_BOOTSTRAP=engine timeout -k 2 290 cargo rustc --locked --profile smoke -j12 -p engine \
    --features simulation-diagnostics --lib -- -Zthreads=8 -Ccodegen-units=128 -Cdebuginfo=2 -Copt-level=0
dep="$CARGO_TARGET_DIR/smoke"
timeout -k 2 290 rustc --edition 2021 -Ccodegen-units=8 -Ldependency="$dep/deps" \
    --extern engine="$dep/libengine.rlib" "$src/funnel.rs" -o "$out/funnel"
echo '3 个种子并行，每个 3 个交易日'
printf '%s\n' 42 7 89 | timeout -k 2 295 xargs -P3 -n1 bash -ec \
    '"$out/funnel" "$1" 3 600101 > "$out/$1.csv" 2>"$out/$1.log"' _
echo '2 个断点进程并行'
printf '%s\n' '42 17137093890714022648' '89 11399573424016178355' | \
    timeout -k 2 295 xargs -P2 -n2 bash -ec \
    'DISPERSION="$2" gdb -q -nx -batch -x "$src/gdb-funnel.py" --args "$out/funnel" "$1" 3 600101 > "$out/$1.gdb" 2>&1' _
```

第三个参数可选，给出证券代码时 stderr 逐拍记录该股正目标、买单受理、拒单和中止。断点通过个人 dispersion_seed 过滤，在上述两组种子都实测命中，回溯第 3 层为 GroupState::run_retail_decision。身份通过账户、全局拍及决策股数交叉核对。改策略后可能不再命中，需重新选样。基线主实验进程各有 7 个线程，抽查 CPU 约 96%–106%。GDB 与程序各一进程，两组同时运行。

## CSV 口径

- holders 统计开盘持股人数，cash_covers_lot 用开盘账户现金、昨收与配置的一手股数、佣金、过户费计算，不等于每拍扣除在途占用后的实际购买力。
- decisions 是全市场当日散户决策次数。checked_people 与 checked 按同拍同账户的 NpcDecisionTraceRecord.codes 判断，包含分析候选和实际选择，不代表对该股有评分。同一次决策可检查多股，不能跨股加总。selected 是最终 PositionDecision 选中的次数。other_buy 是检查含该股但最终选择买另一股票的次数。
- buy_action 为 TryBuy 或 Add。buy_target、buy_executable、buy_round_lot 分别统计目标差额为正、执行差额为正和执行差额至少一手。choices 是最终选择时的动作与原因。均已过个人分析，不展示覆盖前的原始选择。
- buy_submitted 和 sell_submitted 按散户生命周期的 Submitted 计数。Rejected 与 Aborted 可能属于同一次尝试，均未标方向，不能合并为买方过滤数。拆单、工作单复核、资金和保留价等均可影响申报笔数。
