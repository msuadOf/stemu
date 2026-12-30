# R37 事前设计

研究树 4ae6f81a7。用 SystemRandom.sample 从 [10⁹, 2×10⁹) 一次无放回抽取 [七个种子](lab/seeds)，按序冻结，沿用 R35 的 16 / 316 双价，逐局 25 日、五股、Real，ETF 与平准关闭。技术评分记录 B36 仅供核对。按同一价档、同一种子配对。以全部股票分钟无量率、双向分钟、散户首成、15 拍首次复核和最大向下跳价为主，展示缺档、冻结、零量、振幅和价差。无收益门禁。

1. 主六组为 base、cage_wide10、wait_budget、intent_hold、tech_div、combo。后三组分别在 wait_budget 上加主动成交记忆、个人技术权重或两者。
2. wait_adapt 仅去掉等待预算。t_queue 在 wait_budget 上增加做 T 竞争。hot_base、hot_wait、hot_combo 各自在对应组加游资反馈。cost_wait、cost_combo 在对应组加个人风险卖价保护。以上在看结果前冻结。
3. 单列旧种子 2001 和 2004 的高价回放。第二次构建用 replica 重跑 wait_budget 控制诊断漂移。只把前两项中的七个新种子计入留出集。
