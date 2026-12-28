# 开盘风险卖意与虚拟前史最后一日

[个人阈值探针](initial-risk.rs) · [逐股票开盘数据](initial-risk.csv) · [初始资产和受理量](initial-assets.csv) · [对应基线](wealth.csv)

## 两个阶段须分开

07274a49，表单分钟档，seed 7、42、89，每组 2 万散户，第一交易日。先保存开盘前的个人持仓成本，再逐拍检查 PositionRisk 且 executable_delta_shares 为负的记录。使用已发布策略参数的十六进制位恢复个人止损线。CallAuction 是可以提交委托的开盘竞价，PreOpen 是开盘撮合结束后的等待期，交易部拒收新委托。两者都可能发生个人判断。这里只统计意向，不代表已提交或成交。

| 样本 | CallAuction 判断 | 账户与股票去重 | 以前一日收盘价已越线 | 以昨日开盘价已越线 | PreOpen 判断 |
|---|---:|---:|---:|---:|---:|
| 基线 7 | 588 | 459 | 104 | 209 | 971 |
| 基线 42 | 52 | 49 | 49 | 49 | 170 |
| 基线 89 | 32 | 32 | 32 | 30 | 53 |
| 候选 7 | 373 | 307 | 73 | 91 | 853 |
| 候选 42 | 27 | 26 | 26 | 26 | 131 |
| 候选 89 | 24 | 24 | 24 | 22 | 40 |

每一个去重后的账户股票对，使用其开局持仓成本与昨收计算，确实达到本人的止损线。两列历史越线数均按同一开局成本回算，可重叠。成本可能含历史减仓后的调整，历史价位的比较仅是反事实判断，无法还原前史中实际何时持有或何时首次越线。

## 候选实验

原实现按历史成交量抽入场日，在建仓日后逐日估计止损与止盈后的存续成本，但省略最近一整个历史日。seed 7 的 600101 在开盘竞价有 225 个账户股票对触发风险卖意，按昨日开盘价和本人当前成本计算已有 180 个越线。这说明有必要检验近期风险观察是否被遗漏。

92acedfd 在虚拟前史最近一日，按个人每日观察概率决定是否曾在收盘前观察一次。用日 K 开收盘间的线性估值近似所见价格，未假定知道真实盘中路径。开收盘不同时按分向开盘侧取整，不因收盘最后一分才越线而提前卖出。开收盘相同时，开盘已存在相同价位。前史建仓当日不处理卖出，止损和止盈共用原个人风格选择。只在开局估计固定筹码的成本，不生成成交或修改持股份额、现金和已公布 K 线。

三组合计，开盘竞价风险卖意 672 → 424 次，去重后 540 → 357 对，seed 7 的 600101 为 225 → 101 对。按 [wealth.rs](wealth.rs) 另核前 15 拍真实 Submitted，散户买单股数 5,482,300 → 5,694,400，卖单股数 8,565,500 → 7,862,700。三组散户现金、市值、低现金账户数及其市值均保持不变。风险卖意减少不等于市场收益改善，采用与否由完整股票日实验判断。

## 复验

把 src 指向本目录的 initial-risk.rs，选定当前版本的 engine 工作树。需使用与编译的 engine 相同的 serde_json。每版三种子并行，单次运行上限 9 秒。输出按 seed 和代码排序，比对 CSV 除版本名之外的列。初始资产和盘前意愿的第二份对照沿用 [wealth.md](wealth.md) 的命令。

```bash
set -euo pipefail
: "${src:?设置 initial-risk.rs 绝对路径}"
export CARGO_TARGET_DIR="$(mktemp -d)"
echo '编译并发 12，重放并发 3'
timeout -k 2 290 cargo build --locked --profile smoke -p engine -j12 --features simulation-diagnostics
dep="$CARGO_TARGET_DIR/smoke"
json=("$dep"/deps/libserde_json-*.rlib)
test "${#json[@]}" = 1
timeout -k 2 60 rustc --edition 2021 -Ccodegen-units=8 -Ldependency="$dep/deps" \
  --extern engine="$dep/libengine.rlib" --extern serde_json="${json[0]}" "$src" -o "$CARGO_TARGET_DIR/initial-risk"
printf '%s\n' 42 7 89 | timeout 9 xargs -P3 -n1 "$CARGO_TARGET_DIR/initial-risk" | sort -n
```
