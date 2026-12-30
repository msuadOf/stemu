# R22 机构方向计划对照图廊

图廊只读取 [R20 探针](../../r20/probe/README.md)记录，复用 [R20 分时校验](../../r20/charts/gallery.py)。每个价格组都可以选择任意种子、交易日和股票，左右图共用时间指针。图表下方可按机构账户、买卖方向和成交间隔查看每张子单。点击受理或逐笔成交的时间按钮可定位两图。浏览离线单文件需要支持 DecompressionStream 的现代浏览器。

## 生成和复核

在本目录执行，D 为已完成四组实验的缓存目录，R 为本轮共享缓存根。16、17 分别为原价基线、执行记忆，316、317 为相应高价组。高价组以 600610 初价 200 元等比放大，其他股票价格各异。每局均使用 .csv、.minute、.log，固定复核样本还需要 .plans。

```bash
timeout -k1 9 python3 -B -m unittest test_charts
ruff check --no-cache charts.py test_charts.py
flock "$R/lock" timeout -k1 294 python3 -B charts.py "$D"
```

默认 24 路并行，27 个种子、25 日、五股、两档价格，共 6,750 个股票日配对。可加 `--seeds 2004 13` 复核小样本。每对单独压缩并内嵌到 `$D/charts/index.html`。文件可独立移动，不会联网。浏览时在地址后加 `?price=200&seed=2004&day=1&code=600610&range=pulse` 定位到午后的原始检查窗口，或用 `?price=original&sample=2` 查看第二个原价精选样本。

Chromium 交互验证需要现有 Web 项目的 @playwright/test，NODE_PATH 指向已安装依赖的 apps/web/node_modules，TMPDIR 指向本轮独立临时目录。以下命令使用种子 2004 和第 15 日，生成 original.png 与 200.png。

```bash
GALLERY="$D/charts" timeout -k1 9 node --test --test-concurrency=2 --test-timeout=10000 verify.cjs
```

## 统计边界

- `daily.csv` 每个版本每个股票日一行。zero 是连续竞价零成交分钟数，two 是同股同分钟同时有异户主动买和主动卖成交的分钟数。prev、close 以分计。图上金额以元计，股数不转手。
- accepted 计连续竞价期间受理的 InstitutionPlan 子单股数。active、passive 计这些子单在连续期的异户主动与被动成交股数。按 [ADR-0042](../../../../../docs/decisions/0042-trade-maker-taker-leg-semantics.md) 使用 O 行的主动方向，与买卖方向分开。计划单与计划单互成交时，按实际归属分别增加两条腿，两者之和不能与只计一边的市场量直接比较。
- 按同日、受理拍、股票、账户和方向唯一匹配子单，核对同一子单的后续成交编号与剩余量。delayed 是成交拍晚于受理拍的成交股数，属于被动量的一部分。max_delay 是该股票日全部此类子单从受理到任一笔成交的最大交易拍数，没有跨拍成交时为零。午休不占拍，同拍也能发生被动成交。
- 逐笔表不含日内做 T、集合竞价受理或成交，也不把未成交余量视作持续存活。O 行缺少撤单时间和委托限价。前拍对手是买单受理前一拍的卖一、卖单受理前一拍的买一，连续竞价首拍或当时无价则留空。不能用这些字段反推当事人记忆或触发动机。
- `samples.csv` 收录固定样本、各股基线零量分钟中位样本、双向分钟和计划成交变化极值、两版最长跨拍间隔和最大收盘绝对涨跌幅等。等值按种子、日序、代码升序取首例，重复入选合并标签。样本只用于定位，结论应按完整同种子对照核验。
