# GDB 现场观察连续竞价

从工作树根目录执行。使用同一工作树的源码与未优化、带完整 DWARF 的原生二进制。需要带 Python 支持的 GNU GDB、本地调试子进程权限，以及可执行的临时目录。这里只启动独立的无玩家模拟，批量命令在抓到三类现场后结束子进程，不会跑完整交易日。

```bash
export CARGO_TARGET_DIR="$(mktemp -d)"
RUSTC_BOOTSTRAP=engine timeout -k 2 290 cargo rustc --locked -j12 -p engine --lib \
    --features simulation-diagnostics -- -Zthreads=8 -Ccodegen-units=128 -Cdebuginfo=2
dep="$CARGO_TARGET_DIR/debug"
timeout -k 2 290 rustc --edition 2021 -Ccodegen-units=16 -g -Ldependency="$dep/deps" \
    --extern engine="$dep/libengine.rlib" agents/market-emergence/probe.rs -o "$CARGO_TARGET_DIR/probe"
agents/market-microstructure/gdb-check.sh "$CARGO_TARGET_DIR/probe"
```

其中 `-Zthreads` 仅用于编译并发。现场查看可用以下命令代替最后一步，命中三类各一次后停在第三个断点，在 GDB 中用 `info locals`、`bt`、`p *order` 继续检查。可用 `quit` 结束本次模拟。

```bash
gdb -nx -q -x agents/market-microstructure/gdb-match.py --args "$CARGO_TARGET_DIR/probe" 42 small
```

[断点脚本](gdb-match.py) 在 [DeskState::match_incoming](../../packages/engine/src/runtime/desk.rs) 读取真实的到簿委托。调用者 `place` 的 `phase` 必须为 `Continuous`。价格单位为分，数量单位为股，订单标识为 `(StockIdx, serial)`。这里的 `best` 是该次撮合循环看到的对手最优价，同一主动单可以连续命中多次。

- `WAIT` 表示尚有对手报价，但本次剩余委托未穿价。是否留簿还取决于订单属性，无法据此推断委托人的主观耐心。对手为空时已提前退出，不会命中本断点。
- `BUY`、`SELL` 是即将调用 `settle_fill` 的到簿方向。检查档首价和拟结算量，避免拿 [ADR-0042](../../docs/decisions/0042-trade-maker-taker-leg-semantics.md) 的卖腿、买腿推断主动方向。此时事务仍可能回滚，已提交成交量以日志和收盘日 K 对账为准。
- 多线程调度影响不同证券先触发哪个断点，样例只能证明该路径发生过。统计频次请使用逐笔日志。

## 实测

基于 `509d850c`，Rust 1.96.1、GNU GDB 17.1，使用 [small](../market-emergence/README.md) 的 500 散户场景。两个 seed 并行执行，第一批观察如下。GDB 提示缺少 Rust 自动加载脚本，本脚本通过 DWARF 直接取值，未依赖该脚本。

```text
7 MATCH WAIT tick=16 incoming=(3, 25) side=Sell limit=1125 remaining=2700 best=1123
7 MATCH BUY tick=16 incoming=(1, 17) side=Buy limit=2691 remaining=5000 best=2691 resting=(1, 1) fill=5000
7 MATCH SELL tick=16 incoming=(4, 21) side=Sell limit=768 remaining=3300 best=768 resting=(4, 3) fill=3300
42 MATCH SELL tick=16 incoming=(0, 33) side=Sell limit=290 remaining=11100 best=291 resting=(0, 30) fill=11100
42 MATCH BUY tick=16 incoming=(1, 30) side=Buy limit=2690 remaining=1200 best=2690 resting=(1, 26) fill=1200
42 MATCH WAIT tick=16 incoming=(4, 30) side=Buy limit=755 remaining=14900 best=763
```

seed 42 的卖单愿以 290 分卖出，撮合时买一 291 分，档首足以承接 11,100 股。另一只股票有 14,900 股买单报 755 分，距离卖一还差 8 分。复跑时两个 seed 仍分别命中三类，seed 7 首个不穿价样本换成了 `(2, 26)`。可见这些样本的主动委托路径确实可达。是否在盘口变动后及时出现、能否延续到长期零成交日或开板窗口，仍需按证券和时间窗口对账。
