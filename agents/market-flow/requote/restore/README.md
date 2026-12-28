# 机构成交经历存档往返

使用同一[日线探针设置](../../../market-emergence/setup.rs)，每个种子独立创建 GameSession 并推进到指定拍。market 使用 500 名散户、25 家机构和 6 名游资。institution 仅保留 25 家机构。读取存档后立即重存，逐机构比较完整 experience，要求确有个人买单编号及实际付费的持仓记录。最后再推进一个交易拍，若已收盘则先完成民事日切换。该探针没有检验恢复后整条行情路径是否一致。

输出三列依次为种子、具有真实最近买单编号的机构与证券组合数、仍有持仓且累计已付费用为正的机构与证券组合数。运行进程退出码也必须为零。编译方式与[成交实验](../../motives/README.md)一致。D 为实验目录，v 为实验标识，下列命令从仓库根目录执行。

```bash
v=rfill2
dep="$D/build-$v/smoke"
timeout 80 rustc --edition 2021 -Ccodegen-units=16 -Ldependency="$dep/deps" \
  --extern engine="$dep/libengine.rlib" agents/market-flow/requote/restore/check.rs -o "$D/$v-save"
timeout 9 bash -ec '
  for n in 7 42 89; do "$1" "$n" "$2" "$3" & p+=($!); done
  rc=0
  for child in "${p[@]}"; do wait "$child" || rc=1; done
  exit "$rc"
' _ "$D/$v-save" market 255
```

在机构成交经历单独修复版 rfill2（引擎 a8125335）中，market 第 255 拍三个种子均通过，结果如下。

| 种子 | 有买入记录 | 有付费持仓 |
|---|---:|---:|
| 7 | 41 | 79 |
| 42 | 58 | 77 |
| 89 | 47 | 82 |

同一版本的 market 第 15、60 拍及 institution 第 60 拍均在恢复时触发 ValidationFault 2024，表示下一次关注候选拍早于快照拍。market 第 60 拍最先被拒的账户依次是 32、11、19，候选拍分别为 12、10、10。此错误发生在恢复阶段，无法由这些失败样本确认盘中经历往返。不得跳过时间校验或将收盘结果外推至盘中。

## 调度修复后的对照

rqrestore（c48f3f1e）里，单独收到个人经历更新时保留最近一次已安装的关注候选拍和 RNG 状态，随后只用本批实际调度回报刷新。未跳过存档校验。7、42、89 三种子在 market 第 15 拍，以及 market 和 institution 第 60、255 拍，均成功恢复、核对机构经历、再走一拍。第 60 拍读档后对照连续运行，第 61 拍的每个 NPC 候选拍和 RNG 状态一致。这项验证不覆盖任意历史版本存档。
