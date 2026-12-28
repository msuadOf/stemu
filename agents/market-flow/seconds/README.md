# 秒档成交与盘口验收

使用现有 [intraday_trace](../../market-microstructure/README.md) 原生调试宿主的秒档。探针为 500 散户、25 机构、6 游资、5 只股票、首个交易日，无玩家。基线 07274a49 的 [15 个股票日及合计](baseline.csv) 供同样本复验。单日缩小盘只用于寻找异常，不能直接代表沪深实盘或 2 万散户局。

## 复验

在仓库根目录从当前版本构建带诊断的宿主。每个版本各用一个新目录。基线使用已编译的同源独立二进制。3 个种子并行采集，抽查每进程 7 线程，CPU 约 148% 至 153%。分析器对每个文件流式处理，最多并行 8 个文件。不传参数时从 stdin 接收单条完整流。任一输入不完整、重复股票日或档位错误都会报错，所有校验完成后才写 CSV。

```bash
set -euo pipefail
export out="$(mktemp -d)"
export CARGO_TARGET_DIR="$out/target"
echo '编译并发 12，3 个种子并行，含分析共享 295 秒'
timeout -k 2 290 cargo build --locked --profile smoke -j12 -p engine \
  --features simulation-diagnostics --example intraday_trace
export trace="$CARGO_TARGET_DIR/smoke/examples/intraday_trace"
timeout -k 2 295 bash -euo pipefail -c '
  for seed in 42 7 89; do
    "$trace" "$seed" 1 - all 60 > "$out/$seed.jsonl" &
    pids+=($!)
  done
  result=0
  for pid in "${pids[@]}"; do wait "$pid" || result=1; done
  test "$result" -eq 0
  python3 -B agents/market-flow/seconds/seconds.py "$out"/{42,7,89}.jsonl > "$out/summary.csv"
'
timeout 9 python3 -B -m unittest discover -s agents/market-flow/seconds
```

## 口径

仅在 Continuous 统计，每拍一秒。相邻成交指同一证券同一交易日内按发布顺序相邻的两笔 Trade，同拍多笔的间隔为 0，跨午休只数交易秒。跳价为绝对价差，单位分。无成交秒和最长无成交时间包含连续竞价首尾等待。平均间隔和分位数只包括有前后两笔的样本。p50、p95 按排序后向上取整的秩取值。合计以事件为权重，空白表示无样本。冲击和深度恢复复用[原有分析口径](../../market-microstructure/analysis.md)。冲击需要委托前和拍末均有有效双边价，盘口一侧消失时的跳价可能不在冲击样本里。平均恢复时间仅统计已恢复的前五档深度下降样本，未恢复单列。

## 基线观察

213,300 个连续竞价股票秒中 209,002 秒没有成交。7,195 笔成交构成 7,180 对相邻成交，其中 2,897 对发生在同一秒。中位间隔 5 秒，P95 为 107 秒。seed 89 的 600101 最长 2,711 秒无成交。

最大跳价来自 seed 89 的 300260。第 3,104 拍最后一笔主动卖出成交 13,900 股，单价 4,100 分。第 3,108 拍的下一笔成交前买一 4,100 分，卖一 4,377 分，卖侧合计仅 400 股。账户 526 的 Momentum 买单 8589935127 申报 39,300 股，立即买入 400 股，成交价 4,377 分，拍末买一为 4,379 分。相邻成交跳了 277 分。复验要同时检查跳价尾部、无成交秒和成交笔数，以识别交易减少造成的表观改善。
