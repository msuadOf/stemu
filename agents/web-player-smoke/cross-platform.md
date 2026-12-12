# 跨平台玩家冒烟自查（2026-12-13）

先添加玩家用例，确认缺少 session、server、market 模块和 Tauri 测试入口时无法执行。新增 CI 顺序测试也先在旧工作流上失败。随后实现共享用例和宿主启动逻辑，将 CI 浏览器验收移到正式 Server 构建后。

按 [Tauri WebDriver 文档](https://v2.tauri.app/develop/tests/webdriver/) 选择支持三平台的内嵌驱动。直接加入主 workspace 会升级 js-sys，导致 WASM 编译报 E0277。测试程序使用独立 workspace 和 Cargo.lock，正式锁文件保持原样。浏览器保留 Playwright 原生触屏模拟和 WebSocket 观测。

Linux 本地使用 12 个 Cargo jobs、2 个 Playwright workers，单项 10 秒，长验收整批 300 秒。重建正式 WASM 后，隔离依赖的 test:smoke:all 两轮各 6 项通过，Playwright 分别用时 13.6 秒、19.4 秒。第二轮包含 Server 日志端口分块处理修正。CI、发行策略和分发工作流脚本测试共 29 项通过。Web tsc、lint、正式桌面 cargo check、两处 rustfmt、WASM 锁版本检查通过。

完整改动自查确认只涉及测试、构建配置、桌面启动复用和对应文档。交易规则和单位未变，买入数量及五档盘口仍以手展示。测试使用独立存档和子进程。没有验证下单成交、发行安装包、macOS 或 Windows。未运行远程 Actions。Linux 桌面仍输出未配置公司系统或公司行为状态的查询拒绝，虚拟显示环境退出时有 D-Bus 连接提示。
