# Web 前端

股票模拟游戏的共享 React 前端。同一套界面通过 `EngineHost` 连接三种运行形态：

- `wasm`：浏览器 Web Worker 内运行 Rust/WASM 引擎
- `remote`：通过 REST + WebSocket 连接 Axum 服务端
- `tauri`：通过 Tauri command/event 连接桌面端 actor

## 本地运行

首次克隆后，在仓库根目录先生成未纳入 Git 的 WASM 绑定产物：Windows 运行
`scripts\wasm-build.bat`，Linux/macOS 运行 `./scripts/wasm-build.sh`。脚本会安装依赖、
构建 `apps/web-wasm`、复制 `apps/web/wasm-pkg` 并完成一次 Web 构建。之后启动开发服务：

```bash
pnpm --filter web dev
```

同一份 UI 在启动界面选择本地或远程；本地自动区分浏览器 WASM 和桌面 Tauri，
远程显式填写 Server 的 HTTP(S) 地址，对应 WS/WSS 自动派生。开发环境
`VITE_ENGINE_HOST=remote` 与 `VITE_REMOTE_BASE_URL` 仅作为表单初值。
`VITE_REMOTE_TOKEN` 只保留 DEV 行为，生产连接使用 Server 返回的会话凭据；
目标构建脚本剔除上述三个构建环境变量，不将构建机令牌写入可分发 UI。
失败/取消重新选择会等待已提交日终写入、复用首次读档源和明确的新局配置，
不无缝迁移、不降级引擎。浏览器本地多线程还要求安全上下文与 COOP/COEP。

生产部署使用 Rust 服务，不依赖 Node.js 或 Vite preview。四种构建目标和三种
服务启动方式见 [构建与部署](../../docs/build-and-deployment.md)。

### 当前会话 NPC 决策诊断（仅 DEV）

要在 Worker 当前游戏会话启用 NPC trace，先在仓库根目录构建单独的调试 WASM 包，再显式启动 Vite：

```bash
RUSTUP_TOOLCHAIN=nightly-2026-09-05 CARGO_BUILD_JOBS=8 wasm-pack build apps/web-wasm --target web --dev --out-dir ../web/wasm-diagnostics-pkg -- --features simulation-diagnostics --jobs 8
VITE_ENGINE_DIAGNOSTICS=1 corepack pnpm --filter web dev
```

调试包写入 `apps/web/wasm-diagnostics-pkg`，不在 `public` 中；Worker 只在 `import.meta.env.DEV`
且开关精确为 `1` 时加载它，并用同一 `EngineHost` 的会话设置和 seed 创建正在玩的会话。
普通开发、预览和 release 都使用 `apps/web/wasm-pkg`；release 的 `DEV` 条件为 false，不会加载或打包诊断包。

## 验证

在仓库根目录使用 `.nvmrc` 指定的 Node.js 版本。首次运行先按上文生成 WASM，再安装 Chromium。修改 Rust 引擎或 WASM 绑定后需要重新生成 WASM。

```bash
corepack pnpm --filter web exec playwright install chromium
corepack pnpm test:smoke
```

在 Linux、macOS 和 Windows 上使用相同命令。浏览器使用 Chromium，手机流程使用触屏模拟。

| 仓库根目录命令 | 运行范围 |
| --- | --- |
| `corepack pnpm test:smoke` | 全部浏览器用例，共 5 项 |
| `corepack pnpm test:smoke:wasm` | 本地 WASM 的桌面、手机流程和非法地址改回本地 |
| `corepack pnpm test:smoke:remote` | 真实 Server 的桌面、手机流程 |
| `corepack pnpm test:smoke:desktop` | Tauri 真实窗口的桌面流程 |
| `corepack pnpm test:smoke:all` | 以上全部，共 6 项 |

用 `corepack pnpm test:smoke -g 手机 --headed` 可以在图形环境中只看两种浏览器模式的手机流程。
每次调用都构建一次 production 前端。需要 Rust 的目标使用仓库指定的 Rust 1.96.1，自动编译对应程序。
可将 `SMOKE_SERVER_BIN` 设为现有 Server 可执行文件的绝对路径来跳过 Server 编译。每个远程用例独立启动进程，使用随机本地端口和单独的 SQLite 文件。

桌面测试还需安装 [Tauri 系统依赖](https://v2.tauri.app/start/prerequisites/)，无需安装 tauri-driver。
macOS 和 Windows 需要图形会话。无显示器的 Linux 还需 Xvfb、xauth 和 D-Bus，脚本自动启动虚拟显示器。
冷编译计入整批 5 分钟时限，首次使用可先分别运行单目标命令预热缓存。

每次运行生成 HTML 报告，浏览器失败时附截图和 trace。Tauri 使用 WebDriver 请求记录排查失败。
在仓库根目录执行以下命令查看。

```bash
corepack pnpm --filter web exec playwright show-report .tmp/smoke/report
```

前端单元和组件测试使用 Vitest。用 `corepack pnpm --filter web test` 执行完整队列，也可在仓库根目录单独验证一个组件。

```bash
node scripts/run-with-deadline.mjs 10000 -- corepack pnpm --filter web exec vitest run src/components/StartDateInput.test.tsx
```

按改动范围补跑以下检查。

```bash
corepack pnpm --filter web test
corepack pnpm --filter web lint
corepack pnpm --filter web build
corepack pnpm test:e2e
```

`test:e2e` 使用可控时钟的 e2e 构建，适合交易时段、存档和布局回归。
例如 `corepack pnpm test:e2e quick-load-barrier` 只跑日终读档。
两套浏览器测试各自构建到 `apps/web/.tmp/` 下，不覆盖发布目录 `dist`。
默认端口分别为 4183 和 4173，端口被占用时用 `PLAYWRIGHT_PORT` 指定空闲端口。

交易规则由 Rust engine 统一执行，前端校验仅用于及时反馈，不能替代引擎校验。
规则范围见 [`../../docs/trading-rules.md`](../../docs/trading-rules.md)，架构见
[`../../docs/architecture.md`](../../docs/architecture.md)。
