# R24 复验与实验边界

[研究补丁](sell.patch)以 a6c5dd307 的干净引擎为起点，内含 R22 统一执行记忆，不能再叠加 R22 或 R23 补丁。只供 Real 研究，在本分支的独立干净工作树构建。沿用 [R20 探针](../../r20/probe/README.md)，[R22 统一基准](../../r22/experiments/README.md)的缓存根 B 需包含四组原始文件和行情、风险汇总。

## 两项干预

仅处理连续竞价下 ActiveTrader 一天计划中的 Normal 卖出。其他风格、主动买入、风险减仓及拍前可见性规则沿用原行为。使用真实可卖量、原有委托身份、撤单回执和成交，不注入资金、库存或额外订单。研究组由进程启动时的 R24_SELL 确定，不接入产品配置。

- uniform 复跑 R22 并记录假设选择。impact 仅改普通子单起始报价，pace 仅改原单在途复核进度，both 为组合。下文缓存名 sell 代表 both。两项干预均使用个人执行能力估计，单因素是**应用在哪个决策阶段**。
- 个人一笔常规能力 clip 取本人 order_size 的一半与一手的较大值，只用来估计节奏，不决定最小申报量。进度速度 speed 为剩余计划股数除以 clip 和本股当日剩余交易分钟的乘积，向上取到万分之一，最高为 1。剩余分钟由当日已完成分钟和引擎 240 分钟口径相减，不把午休时间计入。这里用每分钟均有机会执行的理论容量，没扣除未观察、排队或无对手的时间，可能高估个人可成交能力。
- 起始报价仅考虑原本按真实买一卖出、双边正常且无本人冲突的普通子单，包含同计划后续子单，排除撤后重报。等待可争取的价差为卖一减买一，冲击成本近似为买一到买二的价差乘下一笔可能卖出的股数，再除以买一股数。缺买二时仅按一档估算。下一笔股数取本次申报后剩余目标和 clip 的较小者。估计量反映相对冲击强度，不是耗尽买一的概率。可让价预算取一档加上买一价格乘本人复核幅度、信心和 speed，额外部分向下取整到分。总成本超过预算时改报卖一，沿用已经算出的合法股数。若价差已超过预算，单独计作 spread_only，只有加入下一笔冲击才超过预算的计作 impact_decisive。
- 在途复核按已等整分钟乘**当前** speed 估算本单应完成的进度，再扣真实已成量。R22 固定每个计划日对应一分钟，本组保留分数进度。每次根据当前余量和剩余时间重估，未假定每秒有新信息，也未对历史速度积分。只有价格、可见量和原有风险判断都合格才申请撤单。收到释放后再凭下次观察决定是否重报。
- Z,S 只覆盖进入上述起始价格比较的子单。按顺序输出全局拍、股票索引、账户、计划号、此前累计成交、剩余目标、clip、分钟余量、speed 万分数、买一价、卖一价、买一股数、下一档价差、拟报股数、最终限价、意见分、信心、复核幅度和是否愿意按买一卖出。价格单位为分。仅按账户、股票、方向和拍唯一匹配真实受理，使用 O 逐笔的原委托拍核对实际成交。submitted 与主动成交不能互相替代。
- sales.csv 的部分字段为事后核算。would_post 表示若启用起始报价比较会改挂卖一的单数，命中 spread_only 或 impact_decisive 之一。speed_limited 是按未缩放的全部预算会愿意成交的子集，与前两者可重叠。above_depth 统计原拟申报量超过买一股数的情况，含薄档零股。later 表示计划已有成交，首单身份由[计划核对](../orders/README.md)另行识别。all_assessed、any_defer、all_defer 分别为全体追价户进入比较、至少一户会改报卖一、全部会改报卖一的同步事件数。启用实验后能看到的同步事件已是新路径，不能用它们反推同一事件本来是否发生。
- review.csv 按 X,C 统计撤单意愿、等待分钟和部分成交，X,A 是付差重报，X,W 是重新等待。partial_proposal 统计拟付差股数少于原单余量的意愿，可能同时受到盘口约束。unmatched 不代表拒单。主动成交股数包含两类重报中实际主动成交的部分。

## 运行

从根目录用 Bash 运行。每个模拟批次 54 路，每个核对批次 24 路，使用同一把长验收锁。使用本机已有 Playwright，设置 NODE_PATH 指向 Web 工程的 node_modules。缓存目录必须新建，避免旧轨迹污染。下列命令在新工作树内应用补丁，结束后移除本次修改。

```bash
set -eu
export B=/data2/home/baiyifan/.cache/stock_market_game/astra-r22/final
export R=$(mktemp -d /data2/home/baiyifan/.cache/stock_market_game/r24-check.XXXXXXXX)
export TMPDIR="$R/tmp" CARGO_TARGET_DIR="$R/target" RUSTC_BOOTSTRAP=1
export H="$PWD/agents/market-flow/choice/r24" P="$PWD/agents/market-flow/choice/r22"
export RUSTFLAGS="-Zthreads=8 -Ccodegen-units=32" CARGO_INCREMENTAL=0
mkdir "$TMPDIR" "$R/sell"
git apply --check "$H/experiments/sell.patch"
git apply "$H/experiments/sell.patch"
timeout -k1 294 cargo build --locked --offline -j16 -p engine --lib --profile smoke --features simulation-diagnostics
(cd "$H/../r20/probe" && bash link.sh "$CARGO_TARGET_DIR/smoke" "$R/sell/probe" --cfg r20_fixed)
git apply -R "$H/experiments/sell.patch"
bash "$H/experiments/run.sh" sell impact pace uniform
cd "$H"
timeout -k1 9 python3 -B -m unittest test_sales test_review test_matrix test_replay
timeout -k1 9 python3 -B matrix.py "$R" "$B"
flock "$R/lock" timeout -k1 294 python3 -B sales.py "$R" "$B" uniform impact pace sell
flock "$R/lock" timeout -k1 294 python3 -B review.py "$R"
flock "$R/lock" timeout -k1 294 python3 -B replay.py "$R" "$B"
export D="$R/sell"
(cd orders && flock "$R/lock" timeout -k1 294 python3 -B first.py "$D" "$R/first")
cd charts
flock "$R/lock" timeout -k1 294 bash -ec 'python3 -B gallery.py "$D" && node verify.cjs "$D/charts"'
```

[图廊验收](../charts/README.md)不依赖外部行情。版本内 16、316 指向 R22 的 17、317，17、317 是各自新候选。仅 uniform 重跑使用自己的 17、317 与 R22 旧 17、317 对齐，避免把旧版图廊中的 main 误作本轮直接对照。
