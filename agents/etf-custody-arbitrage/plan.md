# 宽基 ETF 托管专户、实物申赎套利与零运行时开销守恒验证方案

## 1. 背景与核心问题
上一版实现将 `510300` 建模为独立发行的固定份额证券，导致：
1. **底层资产未真实锚定**：`510300` 额外多出了 20 亿份流通份额，而成份股流通股本一股未锁仓，类似无底层资产的合成合约；
2. **做市商承担方向性库存敞口**：没有一级市场实物申购/赎回（In-Kind Creation / Redemption），做市商无法把库存闭环清零，只能用自有资金硬扛涨跌。

## 2. 真实 A 股 ETF 守恒模型设计

### 2.1 申购赎回清单（PCF）与托管专户（`EtfCustodyVault`）
- 定义 1 个标准篮子单位 `basket_unit_shares`（默认 `1_000_000` 份，对应上交所沪深 300 ETF 申赎篮子量级）。
- 每只成份股 $i$ 在 1 篮子中的精确股数为整数 `pcf[i].shares_per_basket: u64`（按 100 股整数倍取整，满足 `pcf[i] * initial_baskets < constituent[i].float_shares`）。
- **精确 IOPV**：
  $$\text{IOPV} = \text{round}\left(\frac{\sum_i \text{pcf}_i \times P_i}{\text{basket\_unit\_shares}}\right)$$
  全部使用 `i128` 定点整数（分）计算，无浮点误差。
- **开局初始创设（零凭空造股）**：
  - 开局从每只成份股的初始流通盘中划转 `pcf[i] * initial_baskets` 股进入 `EtfCustodyVault.locked_constituents[i]`；
  - 对应铸造 `initial_baskets * basket_unit_shares` 份 `510300` 分配给做市商、平准基金（若开启）及 NPC；
  - 成份股剩余流通股 `float_shares[i] - locked_constituents[i]` 正常分配给 NPC。
- **一级市场实物申购（Creation，零现金产生/消耗）**：
  - 账户扣除 `num_baskets * pcf[i]` 股成份股 → 划入 `vault.locked_constituents[i]`；
  - `vault.issued_shares` 增加 `num_baskets * basket_unit_shares`，同步记入账户 `510300` 持仓（成本按划出成份股加权成本结转）。
- **一级市场实物赎回（Redemption，零现金产生/消耗）**：
  - 账户扣除 `num_baskets * basket_unit_shares` 份 `510300` → `vault.issued_shares` 等额注销；
  - `vault.locked_constituents[i]` 释放 `num_baskets * pcf[i]` 股成份股转入账户。

### 2.2 做市商回归本职：零费率套利 + 双边流动性提供
- `AccountKind::EtfMarketMaker` 适用流动性服务商费率（佣金 0、印花税 0、过户费 0，在 `docs/trading-rules.md` 明确登记）。
- 做市商围绕实时 PCF `IOPV` 双边报价赚取买卖价差，并自动执行实物申赎套利：
  - **溢价/库存偏低**：在二级市场按 PCF 缺口买入成份股，凑齐 $\ge 1$ 篮子立即原子执行 `create_baskets` 铸造 ETF 补回库存；
  - **折价/库存偏高**：持有超额 $\ge 1$ 篮子 ETF 时立即原子执行 `redeem_baskets` 注销 ETF 换回成份股，并在二级市场卖出成份股回笼现金。
- 移除旧版蹩脚的「开启/关闭做市商成份股联动对冲」开关——实物申赎套利天然完成 ETF 与成份股的资金/股权联动。

## 3. 零运行时开销的三层验证体系
**硬约束**：生产运行路径（`Session::step()`）中**不引入任何全市场扫描或额外校验开销**；所有验证严格限定在离线形式化证明与测试套件中。

1. **第一层：Z3 SMT-LIB2 形式化归纳证明**（`packages/engine/formal/etf_conservation.smt2`）
   - 使用 `/usr/bin/z3` 对初始创设、二级市场撮合（含税费）、一级市场实物申购、一级市场实物赎回证明归纳不变量（全部反例查询返回 `unsat`）。
2. **第二层：测试专用守恒断言器**（仅位于 `tests/etf_conservation.rs`，生产二进制零开销）
   - 校验全市场现金守恒（含累计税费）、成份股股权守恒（交易账户 + 托管专户）、ETF 100% 实物足额抵押守恒。
3. **第三层：真实引擎逐拍状态机回归测试**（`packages/engine/tests/etf_conservation.rs`）
   - 驱动真实 `Session` 运行多日随机/极端行情、平准基金干预、做市商申赎与存档往返，在测试代码中逐拍断言全部三条守恒公理误差为 `0`。
