# R17 双模式分时图廊与盘口统计

## 复算

从本目录执行。D 指向包含 `real`、`simple` 两个子目录的独立实验目录。每种策略每个种子需要同名的 .csv、.minute、.depth、.flow。默认种子 7、13、42、89、503、607、709、2001 至 2005，每局 5 日、5 股。自定义种子或日数时传 `--seeds 7,13 --days 2` 等参数。

```bash
timeout -k 1 9 python3 -B -m unittest test_gallery
flock "$D/lock" timeout -k 1 294 python3 -B gallery.py "$D"
```

[分析脚本](gallery.py)默认 24 个进程，核对 CSV 日期、证券、日 K、逐拍成交量和方向、盘口价位顺序和报价范围、买卖一、全盘口内圈计数边界。图廊与结果写入 D 下的 charts。研究用分钟与五档按[交易时钟](../../../../docs/decisions/0011-market-time-observations-and-position-risk.md)观测，不扩展[游戏历史归档](../../../../docs/decisions/0045-daily-candle-only-market-archive.md)。

- index.html 包含所选交易日的真实分钟数据，可单独离线打开。左边 Real，右边 Simple。拖滑块或移动指针联动两图盘口，单击锁定。盘口条长度按该图该分钟十档最大股数缩放。价差与量柱按该图本日各自峰值缩放。价格默认共用相对昨收的 bp 轴，日内放大后不可跨图比高度。
- summary.csv 为全体与分股统计，seeds.csv 另按种子拆分，daily.csv 每股票日一行。samples.csv 的样本包含最小种子 600610 首日、逐股 Real 中位活跃日、两模式各自最长静默、最长平价、振幅最大、三拍成交一分反转最多，以及 Simple 相对 Real 双边五档齐全分钟增量最大与最小的股票日。相同键合并标签，同分按种子、日序、证券代码升序取首项。极值样本看机制，总体分布看全表。
- 个股统一走一分钟一拍。开盘集合第 10 拍和收盘集合第 255 拍单列，集合只显示清算拍对应的委托流量，不展示连续竞价五档。连续竞价为 16–135、136–252 共 237 拍，午休断开。蓝线按拍末成交，黄线为含集合的累计 VWAP。当日首笔前留白，此后无量沿用当日最近价并加灰底。指针下成交价只在该拍成交时展示。

## 指标

[分时函数](shape.py)从研究提交 7be68a8d5 的 R15 shape.py 与 R16 bins.py 移植。分与 bp 均以连续竞价拍末为准，1 bp 为万分之一。比率列通常以 % 表示，分母为零时留空。

| 字段 | 统计范围与分母 |
|---|---|
| full5_pct | 每侧至少五档的分钟 / 237 个连续竞价分钟，涨跌停和缺档分钟保留 |
| ladder5_pct | 买卖各五档均逐分相邻的分钟 / 全部连续竞价分钟。允许买卖一价差大于一分 |
| inner_coverage_pct | 最新价上下 1 至 5 分内已挂买、卖的目标价位数之和 / 同区间合法目标价位总数。遇涨跌停裁切，未成交以昨收为锚，不把锚价本身计入。分子读取全盘口，可能包括可见五档外的价格 |
| inner_full_pct | 双侧合法内圈目标全部覆盖的分钟 / 全部连续竞价分钟 |
| bid_shares_mean、ask_shares_mean | 每分钟可见买、卖各五档挂单股数之和的平均，缺档计零 |
| accepted_mean、cancelled_mean | 每连续竞价分钟 Submitted 及 Terminated 中 Voluntary、RetailReview、Reprice 的张数，不含日终失效。受理含可立即成交的订单，不能等同于被动补单 |
| entered_mean、left_mean | 相邻拍可见五档中进入或离开的同侧价位数除以总连续分钟。各半日首拍计零。排名变化和成交也能引起该值变化 |
| quiet_full_pct、quiet_one_pct | 零量分钟中双侧五档齐全、买卖一价差一分的分钟占比 |
| missing_pct、gap_p50/90/99、gap_bp_p50/90/99 | 至少一侧缺档的分钟占比。价差分位仅含双边有价拍，逐拍除以该股当日昨收再取 bp 分位 |
| zero_pct、flat60、silent60 | 零量分钟占比，至少一次同价或无量持续 60 分钟的股票日数。flat_p50 取当日有可见价的日最长同价中位数，silent_p50 保留整日无量 |
| liquid_zig_pct、zig_step_bp | 相邻三分钟末价按一分完全折返的次数 / 三分钟各有成交的窗口数，及每次折返平均单腿幅度。zig_pct 则允许无量沿用价格 |
| peak_pct_p50、amplitude_p50_bp | 同半日最大五分钟成交量 / 全天连续成交量的逐日中位数，和日 K 高低价差 / 昨收的中位 bp |
| first_rate、morning_rate、afternoon_rate、late_rate | 各时段合计量 / 总连续期量 / 各自分钟数，以 % 表示。依次 30、90、90、27 分钟。opening_pct 等另按含集合的全天量计算 |
| own、own_pct、two | 同户成交股数及占全天成交量百分比，及异主主动买卖均有成交的连续竞价分钟数。方向遵循 [ADR-0042](../../../../docs/decisions/0042-trade-maker-taker-leg-semantics.md) |
