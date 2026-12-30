# R33　2018 的 300260 为什么仅在组合组冻结

**冻结时没有新买单。** R32 高价 combo 从第 11 日起出现 5 个冻结日。按同半日连续至少 60 拍末无买一且无成交，分别为第 11 日 17–84、13 日 16–135、16 日 16–106、20 日 16–130 和 136–252、21 日 16–106。六窗共 602 拍，有 599 张申卖。[相同日拍](windows.csv)的 base、guard、keep 分别有 184、180、163 张申买，其中机构占 167、162、139 张。combo 这五天整个连续竞价阶段也没有机构申买，只有 32 张散户买单。

- combo 六窗内该股 3,045 次散户复核中有 36 次正目标，全部是 DipBuyer 的 PositionRisk，不参与 [keep 的重选](../../../../../packages/engine/src/behavior/heuristics.rs#L78)，也无一次放宽预算。21 次已有反向卖单，先请求撤单。其余 15 次无在途，无买一，抽到被动且在产生有效报价前放弃。[等待报价](../../../../../packages/engine/src/strategy/zi_noise.rs#L452)在缺买一时从最新价往下试价，若触及卖一或跌出下界则返回空。日志未记录此次候选价，不能区分具体触发条件。
- 第 11 日第 16 拍，520 户机构做 T 在 513.02 元卖给 93 户，吃掉剩下的 1,500 股买盘。第 85 拍 298 户主动买 2,400 股，全部在 513.03 元成交，没有买余。第 95 拍 374 户报买 1,500 股，买一才出现在 436.01 元。第 20 日 277、374 户第 11、13 拍的 3,400 股申买均被 PreOpen 阶段门拒绝。连续竞价只有第 131 拍 238 户买 2,100 股，全在 152.84 元成交。下午 10 个买目标均先请求撤卖。
- 仅比较该股到达记录 N31，combo 与 base、guard 各自第 13 条就不同（首日第 6 拍与第 7 拍），与 keep 在第 219 条不同（首日第 39 拍与第 40 拍）。因此有明确的早期路径分叉和随后买方枯竭，未见两个开关在冻结窗口中直接互斥；无法凭这一个种子排除更早的间接作用，也无法解释每家机构停止买入的全部原因。

在本目录运行。只读 R32 四局原始数据，按 4 进程并行。表内 16–252 是全天连续竞价，勿与子窗口累加。seen 和 buy_goal 是散户观察与正目标，prior_sell 为需先撤卖，pass 为被动无有效报价，wider 为正目标且保护预算超过一分。buy、sell 以 O 申报计，inst 包含方向与做 T。qty 和 take 分别是成交股数、主动买入股数。

```bash
export R=/data2/home/baiyifan/.cache/stock_market_game/astra-r33
mkdir -p "$R/tmp/freeze"
out=$(mktemp -d "$R/tmp/freeze/check-XXXXXXXX")
timeout -k1 9 /usr/bin/python3 -B -m unittest
timeout -k1 9 /usr/bin/python3 -B freeze.py "$R/../astra-r32" "$out"
cmp windows.csv "$out/windows.csv"
```
