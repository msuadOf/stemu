# 关闭 diagnostics 的独立对照

基线为本地 `509d850c`。沿用 [probe.rs](../market-emergence/probe.rs) 的 `horizon`，无玩家输入，500 名散户、25 家机构、6 路游资、5 股，每分钟 1 拍，含开收盘各阶段共 255 拍。各 seed 独立进程连续运行 25 个交易日。编译用 `cargo build --profile smoke --locked -j12 -p engine`，未启用 `simulation-diagnostics`，engine 编译使用 8 个前端线程与 128 个 codegen units。模拟并发 3，观察到 3 个进程各有 7 个线程，CPU 各约 112% 至 115%。

本轮重跑的每个 seed 各 125 行、每行 25 字段都与 [历史样本](../market-lab/samples.csv) 对应 `top` 行一致（去掉归档附加的 variant、mode）。保留原始 CSV 的 SHA256，复用历史样本以免重复入库。

| seed | 全天成交股数合计 | 零成交股票日 | 其中 600101 | 封涨后开板 / 封涨 | CSV SHA256 |
| --- | ---: | ---: | ---: | ---: | --- |
| 42 | 42,048,873 | 20 | 19 | 4 / 4 | `4d6dbc991de5c9537f814a2545a31b5590fc71b49325d392fc7e0e4739001892` |
| 7 | 41,132,579 | 1 | 0 | 3 / 3 | `1196971620da93a8bf153a6a49694a26ed299cbd0f8fd30708c36923a340f76e` |
| 89 | 49,936,377 | 24 | 22 | 4 / 4 | `20691fce2f5ed067ca1c334a9a08af457a10e9c490e6c748596de70cce070d0b` |

表内含最初 5 个交易日，方便短程逐拍复盘。剔除它们后，300 股票日有 40 个零成交，37 个集中在 600101。观察到的 8 个封涨股票日都出现封后低于涨停价的成交。选取的是包含已知异常的 3 个 seed，频率不能外推至更大市场或现实 A 股。

- seed 89 的 600610 在 2030-01-02 封涨 84 拍，首封后仍有 181,200 股以涨停价成交，次日 600101 零成交。
- seed 42 的 600101 在 2030-01-04 首次零成交，排除前 5 日后从 2030-01-09 起连续 3 个交易日零成交。
- seed 7 的 600610 在 2030-01-11 封涨 228 拍，之后仍有低于涨停价的成交。

## 对照调试输出

在仓库根目录运行下列命令。默认对照上述归档，也可用 `--reference` 指定同 seed 的独立 `probe.rs` 原始输出。输入允许只含部分股票，须从首日开始并完整覆盖选定交易日。

```sh
python3 agents/market-microstructure/control.py TRACE.jsonl
python3 agents/market-microstructure/control.py TRACE.jsonl --reference 42.csv
```

工具按股票日检查每拍编号及日终完整性、涨跌停价，从逐笔复算有成交日的最高、最低、收盘与成交量，零成交日保留引擎日 K 标记价并与对照核验。按 [metrics.rs](../market-emergence/metrics.rs) 口径复算涨跌停价成交量、连续竞价拍末封涨拍数、是否开板以及首封后涨停价成交量。开板含封单消失或封后低价成交。首封后统计包括再封和后续集合竞价，不据此判断买卖主动性。

该对照可以检出上述量价、封单或完整性偏差。未启用诊断的旧探针只输出股票日级数据，不能由其证明每个委托、成交顺序或拍内盘口变化均相同。

## 追加逐笔核对

本轮另外为关闭 feature 的 [probe.rs](../market-emergence/probe.rs) 增加可选的第三个参数。它只新建文件，逐笔写出无表头 CSV，依次为日期、日内拍号、证券代码、价格（分）、股数、卖方账户、买方账户、事件序号。默认不写。对照时要求两份日志覆盖相同日期与股票，以下以全市场 25 日为例。先单独按 [run.sh](../market-emergence/run.sh) 编译普通版 probe，使用与诊断版隔离的目录。

```bash
"$probe" 42 horizon "$out/42.off" > "$out/42.csv"
python3 agents/market-microstructure/control.py "$out/42.jsonl" \
    --reference "$out/42.csv" --receipts "$out/42.off"
```

同时指定 --receipts 时按原顺序逐条匹配以上八项，额外或缺失的成交均会失败。只校验成交回报和前述日级指标，不涵盖未成交委托顺序、账户终值和全部内部状态。
