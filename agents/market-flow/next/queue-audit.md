# 分钟档的封涨、撤单和动量申报

[queue_audit.py](queue_audit.py) 对 [intraday_trace](../../market-microstructure/README.md) 输出的一份完整分钟档 JSONL 运行。每股票日从连续竞价第 16 拍到第 252 拍依次扫描，仅以拍末卖盘为空且买一在涨停价认定封涨。首封至首次失去队列的持续拍数记入 duration，未失去队列的持续时间在连续竞价结束处截尾，loss 留空。reseals 是其后重新出现封单的次数，sealed 表示最后一个连续竞价拍末是否仍有封单。

momentum_bids 和 momentum_qty 按上一拍封涨且下一拍仍在连续竞价时，动量游资真实 Submitted 买方申报计数和计股数。数据源不含每笔申报限价，不能单凭该列判断成交或入簿价位。loss_upper_sold 是失去封单当拍主动卖出的涨停价成交股数，prior_upper_bid 是上一拍涨停买一股数，loss_terminations 包含全部原因的委托终止。不能把整拍的终止数当作主动撤销的封单数量。无首封、无失去队列时相关字段留空。

在仓库根目录运行，输出到独立工作目录。单元测试和已有日志的三种子并行复核都在 9 秒内完成。

```bash
timeout 9 python3 -B -m unittest discover -s agents/market-flow/next -p test_queue_audit.py
export trace_dir=/path/to/trace
export out="$(mktemp -d)"
printf '%s\n' 42 7 89 | timeout 9 xargs -P3 -n1 bash -ec \
  'python3 -B agents/market-flow/next/queue_audit.py "$trace_dir/$1.jsonl" > "$out/$1.csv"' _
```

## 可重复的观察

基线 07274a49 的动量排队候选 b07c5793 在种子 42、7、89 共 375 个股票日里出现 6 次首封，均失去队列，合计 3 次再封，上一拍封涨后的动量买单 0 笔。6 次失去队列当拍的涨停价主动卖量均等于前一拍涨停买一股数，其中 5 次完全没有委托终止，另 1 次有 1 条终止。报价风险需要逐笔验证。

追踪同批分钟档三位动量账户，在 20 分钟窗口涨幅大于 3% 且拍末封涨的 78 个股票拍内，234 个潜在账户观察中，194 个当日已买入，40 个未买入且仍有在途单。这里没有用注意力或量比继续筛选，不代表本人实际观察次数。原方案将未入队的低位在途单和同价排队一并挡住。例见种子 89 首日 600610 第 39 拍，按委托号回放 Submitted 并减去成交和终止，三位动量账户共有 95 笔未结委托。

控制其他游资候选后，999abc21 的普通追涨在有工作单时等待、按已购扣减需求，仍未解决低价挂单长期占用。在这三种子里仅 1 个股票日首封、首次持续 1 拍、之后再封 6 次，上一拍封涨后的动量买单仍为 0 笔。这说明把所有工作单一律保留不足以表达本人重估需求。
