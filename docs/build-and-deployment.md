# 构建与部署

现行产品选择见 [ADR-0027](decisions/0027-runtime-deployment-and-build-targets.md)，
标签发布与 Pages 见 [ADR-0028](decisions/0028-tagged-release-and-static-pages.md)。
一份 UI 在启动时选择本地或远程宿主；部署服务是原生 Rust 程序，不用 Node.js
或 Vite preview 承载生产页面。游戏交易与日终存档规则不因部署方式改变。

## 构建目标

产品构建规则放在仓库脚本中，CI/CD 只负责触发、平台矩阵、工具准备、缓存、门禁与
制品传输。`ci.yml` 与 `distributions.yml` 使用同一个前端入口：

```sh
node scripts/frontend-build.mjs --jobs 8
```

该入口负责固定锁文件安装、WASM 多线程编译、源/复制后线程校验、生产 WASM 校验、
清除旧生成包并复制、TypeScript 与 Vite 构建，输出 `apps/web/dist/`。整个流程共享
300000ms 外部进程树 deadline，失败不继续后续阶段。需要先准备固定版本 pnpm、
Node、WASM nightly 与 wasm-pack；`--dry-run` 只展示命令，不生成制品。
本地原有 `wasm-build.sh/.bat` 入口也转交该脚本，并显式使用
`--package-manager corepack`；CI 使用已安装的固定 pnpm，不要求 runner 安装 Corepack。
原生 UI 目标的隔离前端构建复用 `frontend-build-plan.mjs` 中同一套命令定义；
已有前端时仍通过 `--frontend-dist` 复用，不改游戏逻辑、交易语义或存档契约。

在仓库根目录选择目标，Linux/macOS 使用 shell，Windows 使用 batch：

```sh
./scripts/build.sh desktop --jobs 8
./scripts/build.sh webui --jobs 8
./scripts/build.sh webui-server --jobs 8
./scripts/build.sh server --jobs 8
```

```bat
scripts\build.bat desktop --jobs 8
scripts\build.bat webui --jobs 8
scripts\build.bat webui-server --jobs 8
scripts\build.bat server --jobs 8
```

| 目标 | 制品 | 建议启动方式（服务显式传参） |
|---|---|---|
| `desktop` | Tauri 原生安装包/应用包 | 应用启动后选择本地或远程 |
| `webui` | 原生服务程序 + `webui/` 前端资源 | `--services webui`：仅分发 WebUI；浏览器可选本地或远程引擎 |
| `webui-server` | 原生服务程序 + 同一份 `webui/` 前端资源 | `--services all`：WebUI 和游戏 Server 同时提供 |
| `server` | 纯 Server 原生程序 | `--services server`：只提供游戏 API/WS，不提供 WebUI |

产物位于 `target/build-artifacts/<目标>/`，不是源码目录中的开发服务。
先查看规划可以使用 `--dry-run`；它不编译，也不证明对应平台制品已经可运行。
编译不运行回归；`ci.yml` 仅保留手动开发诊断入口，与产品构建和标签发布独立。

已有制品目录默认拒绝覆盖或删除，避免混入旧资源或改写用户文件。重复构建可选择
制品根目录内的新目录，例如：

```sh
./scripts/build.sh server --jobs 8 --output target/build-artifacts/server-next
```

### 构建机与部署机

- `server` 的 shell/batch 构建入口在调用 Node 前分流，只执行 Rust 构建与制品整理，
  不安装 pnpm，不生成 WASM，不要求前端或 Tauri 工具链。
  Linux/macOS 的进程树监督和无覆盖发布需要 GNU timeout/mv；macOS 使用
  coreutils 的 gtimeout/gmv。
  Windows 入口使用系统 PowerShell。它们是构建机工具，不是部署服务的依赖。
- 其他目标的构建机需要 Node、仓库固定的 Corepack pnpm、Rust、wasm-pack 及固定
  WASM nightly；`desktop` 另需 Tauri CLI 和平台开发依赖。
  构建前先检查 `cargo tauri --version`；缺少子命令时需先准备 Tauri 2 CLI，
  不把 `cargo build` 成功视为安装包已经生成。
- 部署成品不要求安装 Node、pnpm 或 Rust。原生程序仍需要目标操作系统的正常
  运行库；桌面应用需要平台 WebView 等 Tauri 运行依赖，不能把“无 Node”说成
  “无任何操作系统依赖”。
- 制品按对应操作系统原生构建。Linux 原生桌面为 deb/rpm/AppImage，Windows 为
  MSI/NSIS，macOS 为 app/dmg。此次明确使用 Tauri `--no-sign`，不进行发行者签名、
  公证；公开发布仅由有效标签触发。Windows MSI 使用 `zh-CN`（936 代码页）以支持现有中文产品名。
  固定 CLI 的原生 MacOsBundle/Dmg 路径本身已跳过二进制补丁；macOS 另显式传
  `--no-binary-patching` 作为防御性配置，不宣称修复了已复现的 ARM 启动缺陷。
  Apple 链接器为 ARM 程序生成的必要 ad-hoc 标记不属于 Developer ID 发行签名或公证。
  当前没有 updater，不需要每种 bundle 的更新器识别补丁。
  [既有矩阵](../scripts/desktop/build-matrix.mjs) 的实验性交叉路线仍保留原边界。

构建时从 `rustc -vV` 读取真实主机 target，并显式传给 Cargo/Tauri，防止全局
`build.target` 配置将新程序写到另一个目录却误发布旧缓存。Server/Web 复用独立
Cargo 缓存。
Desktop 同样复用独立 Cargo 编译缓存，每轮先清除对应原生 target 的旧 bundle，
再由本轮成功的 Tauri 命令重新生成，不能把缓存中的旧安装包发布为新制品。
监督覆盖构建、发布和本次临时目录清理，总上限 300000ms；超时或清理无法确认
时明确失败，不冒充成功。大型 Desktop 目录清理时限仍须在真实打包环境核验。

### GitHub 三平台未签名分发

每次 push 到远端 `main`（包括 PR 合并和纯文档改动）都会触发
[Build Web and deploy Pages](../.github/workflows/build-web.yml)。每次推送按该次分支头构建一份静态 WASM 网页，成功后部署至 [GitHub Pages](https://gh.02f.cc/stock_market_game/)。
同一分支的 Web 工作流在构建前排队。其他分支的 push 和未合入的 PR 不触发此自动部署。
若构建失败，保留上次部署。可在 Actions 中查看对应提交的运行记录并重跑。

自动部署通过 `distributions.yml` 选择 `product: web`，不会创建 Release，也不会构建桌面端和 Server。标签发布和手动 Build All 仍复用各自当次生成的网页制品。独立手动按钮如下：

| Actions 名称 | 内容 |
|---|---|
| Build Windows Desktop | Windows MSI/NSIS/便携 ZIP |
| Build Linux Desktop | Linux DEB/RPM/AppImage/便携 ZIP |
| Build macOS Desktop | macOS app/DMG/ZIP/tar.gz |
| Build Server (three platforms) | 三平台纯 Server CLI 归档 |
| Build Web and deploy Pages | 静态 Web ZIP/tar.gz + Pages 部署 |
| Build WebUI Server (three platforms) | 三平台网页服务＋游戏后端 CLI 与静态资源 ZIP/tar.gz |
| Build All and deploy Pages | 一次构建以上全部制品，并部署本轮静态 Web 到 Pages |

默认选 `main` 最新 commit，也可在 Actions 选择分支；启动后固定提交 SHA。
以上为七个独立产品入口；CI 和 Unsigned distributions 另保留维护用手动入口。
安装包下载文件名统一使用 ASCII 并带平台前缀，避免 GitHub 删除中文造成清单不一致；
应用显示名称、安装包内容及归档内部的中文 app 名称保持不变。
All 复用一次全量构建，成功后直接部署同轮 Pages 制品，不重复编译 Web。
WebUI Server 部署无需 Node.js，可选择只启动网页服务、只启动后端或同时启动两者。
新增独立按钮需定义进入默认分支后才会出现在 Actions 列表；定义尚在工作分支时，
可通过已有 Unsigned distributions 入口选择该分支及 `product: web` 验证静态制品，
这不会部署 Pages。

有效标签为 `v1.2.3` 格式或 `test-20261002-120000` / `test-abc1234` 格式。
标签 push 后校验标签和固定源码 SHA，直接构建全平台分发，校验十组 manifest/哈希并发布 Release，
所有有效标签均更新 Pages。`test-*` 标为预发行；不自动修改产品自身版本号。
Release 附 `release-source.json` 记录源码 SHA，manifest 文件名按产品/target 唯一化。
最终 Release collector 除文件、大小与 SHA-256 外，复用原生归档 producer 的
`requireDistributionFormats` 检查每组最低格式：Windows Desktop 为 MSI/NSIS/便携 ZIP，
Linux Desktop 为 DEB/RPM/AppImage/便携 ZIP，macOS Desktop 为 DMG/app ZIP/app tar.gz；
Desktop 清单同时保留 LICENSE，Server、WebUI Server 与静态 Web 均须有 ZIP/tar.gz。
格式必须匹配对应产品与 target 的文件名，缺任一格式即明确失败，不创建收集输出或上传 draft。
这不要求独立手动产品入口额外构建其他平台，也不增加签名、公证或归档内容 smoke。
公开前先上传 draft；中途失败可能留下 draft，应检查后再处理，脚本不覆盖旧资产。

三平台构建规则：

- Ubuntu 24.04 / Windows Server 2022 / macOS 15 原生 runner；根据 `rustc -vV`
  标注实际 target 与架构，不声称一个原生包支持其他架构，也不生成 universal 包。
- 纯 Server 三平台任务独立于前端，使用原有无 Node shell/batch 编译入口。
  Actions runner 自带 Node 仅用于归档工具；Server 编译与部署
  不依赖 Node，纯 Server 任务不安装 Node、pnpm、WASM 或 Tauri。
- Desktop / WebUI Server 共用本次 workflow 的一份生产前端；固定 WASM nightly、
  wasm-pack 0.13.1 与 pnpm 11.19.0，原生 Desktop 下载官方 Tauri CLI 2.12.1。
  不跨 workflow 缓存前端；各原生产品只复用平台/架构隔离的 Cargo 编译缓存。
- 编译失败同样保存已完成的 Cargo 缓存，但失败制品不打包、不上传。所有编译和
  归档命令继续受各阶段的 300000ms 进程树上限约束，不通过放宽期限掩盖冷构建失败。
  Desktop 先以 `--compile-only` 在独立受限阶段编译原生桌面库，再在另一受限阶段
  链接可执行程序并生成安装包；两者使用相同 Tauri feature graph、配置和 native target。
  库阶段显式启用与固定 CLI 相同的 `tauri/custom-protocol`，设置相同的 `TAURI_CONFIG`
  覆盖值，执行 Cargo `--lib`，不提前执行 CLI 默认追加的 `--bins`。
  不用裸 `engine --lib` 预热冒充整个桌面依赖图，避免前端、SDK 冷编译及打包下载
  叠加在同一条命令内耗尽时限。编译阶段不清除 bundle、不发布制品。
  当前仅发布 Desktop，Rust 壳库只生成供桌面可执行程序/测试链接的 `rlib`，不额外
  链接未使用的 mobile FFI `staticlib`/`cdylib`；Windows 冷链接不能通过输出三份
  重复引擎或放宽时限解决。未来如需原生移动宿主，须重新定义其 FFI 产物契约。
- 产品构建和标签发布不调用 CI，不执行契约测试、回归、Clippy、lint、浏览器或
  原生服务 smoke，也不安装 Playwright 浏览器。生产 TypeScript 编译、工具版本、
  WASM 能力与发布边界检查、manifest/大小/SHA-256 核验继续保留。
  原有 `ci.yml` 仅供手动开发诊断，保留其回归、Clippy、lint 与 E2E；
  不将“打包成功”当作游戏回归或 GUI 安装验收。

| 产品 | Actions 下载产物（包含大小及 SHA-256 manifest） |
|---|---|
| Windows Desktop | MSI、NSIS 安装程序、免安装 ZIP（exe + LICENSE） |
| Linux Desktop | DEB、RPM、AppImage、免安装 ZIP（AppImage + LICENSE） |
| macOS Desktop | DMG、保留应用权限/内部相对链接的 app ZIP 和 tar.gz |
| 三平台纯 Server | ZIP / tar.gz，仅 `server[.exe]` 单文件 CLI 与 LICENSE |
| 三平台 WebUI Server | ZIP / tar.gz，CLI + 同目录 `webui/` 静态资源 + LICENSE |

手动产物只上传为 Actions artifacts；有效标签额外发布 Release。流程不自动推送
标签、不配置签名凭据。
未签名包可能被 SmartScreen/Gatekeeper 提示或拦截；便携版仍依赖正常操作系统
运行库，Windows 需要 WebView2，Linux AppImage 的 FUSE/提取运行能力和 Linux
发行版运行库兼容性须在部署机确认，不承诺无系统依赖。

本地已生成制品可独立打包，输出 `target/distributions/NAME` 必须尚不存在：

```sh
node scripts/run-long-validation.mjs 300000 -- node scripts/package-distributions.mjs webui-server --input target/build-artifacts/webui-server --output target/distributions/webui-server --target x86_64-unknown-linux-gnu
```

归档阶段不编译，显式拒绝目标/主机架构不符、缺失安装格式、空文件、外部链接与
输出覆盖。Unix ZIP/tar.gz 保存可执行权限；macOS 应用只允许内部相对链接。
macOS ZIP 使用系统 BSD tar/libarchive，显式写 UTF-8 文件名，不依赖 Apple 旧 zip
不支持的 `-UN=UTF8` 选项；Linux 使用 Info-ZIP，Windows 使用 PowerShell。
其他系统须替换为真实 native target，不通过改参数伪装成交叉编译。

CI 的原生阶段使用 `--frontend-dist target/ci-frontend` 避免反复编译相同 UI。
此选项只适用于 UI 目标，要求工作区内无符号链接的完整生产目录，原生构建前
检查 HTML 和发布 WASM；不会绕过 WASM 私有诊断导出检查。普通构建不传此选项
仍自行安装依赖和生成前端。传入其他自建目录的源码一致性由调用者负责。

未签名开关和 MSI 语言依据 Tauri 官方固定版本的
[build CLI](https://github.com/tauri-apps/tauri/blob/tauri-cli-v2.12.1/crates/tauri-cli/src/build.rs)、
[macOS bundler](https://github.com/tauri-apps/tauri/blob/tauri-v2.9.5/crates/tauri-bundler/src/bundle/macos/app.rs)
与 [WiX 语言映射](https://github.com/tauri-apps/tauri/blob/tauri-cli-v2.12.1/crates/tauri-bundler/src/bundle/windows/msi/languages.json)。

## 静态 Web 与 GitHub Pages

静态 Web 无需部署 Server、Node 或 Rust。本地模式由访问者浏览器运行 WASM 引擎，
远程模式连接用户填写的 Server。Pages 需将仓库站点的 build type 设为 GitHub Actions，
并允许 `github-pages` environment 接受拟部署的分支及 `v*`/`test-*` 标签；工作流不
擅自关闭已有的环境保护或审批。

`Build Web and deploy Pages` 手动按钮及所有有效标签均更新 Pages。上传的 Web
ZIP/tar.gz 含纯静态资源及 `build-info.json` 源码 SHA，可自行解压托管；仓库站点
按 `/<仓库名>/` 编译，根站点按 `/`。资源路径不同时必须重新编译，不把 ZIP 当作
可双击的离线文件：浏览器需要 HTTPS/认可的回环 HTTP、安全上下文及 Service Worker。

完整本地 Pages 编译可用：

```sh
node scripts/frontend-build.mjs --jobs 8 --pages-base /stock_market_game/
```

Pages 不提供自定义 COOP/COEP。仅 `pages` 模式启用受仓库 scope 限制的隔离
Service Worker：首次访问在 App 导入、读档和开局前刷新一次；失败显示详情，
不无限刷新、不在游戏日内刷新，不缓存游戏存档或静态资源，不绕过远程 API 的
CORS/凭据。普通 Desktop/WebUI Server 不启用此引导。
浏览器不支持该隔离方式时明确失败，不静默切为单线程。

共享前端构建后，Actions 仅重跑 Vite 生成独立 `dist-pages/`，不重复编译 WASM，
随后打包并上传 Pages 站点。浏览器定向 smoke 保留为独立开发工具，不在发布链路
运行；其两股票、七 NPC 与显式线程预算只能验证短 fixture，不能作为默认两万
NPC 开局的性能验收。
标签成功发包后回收本标签的不可跨标签复用缓存；失败留进度，活动构建时暂缓。
缓存总量只剩受保护项仍超 10GB 时明确报错，而不是盲删未知最新缓存或谎报成功。

## 部署服务的三种启动方式

将整个部署目录复制到对应系统，保留可执行程序和 `webui/` 的相对位置。
默认资源目录相对于可执行程序解析，不取决于终端当前工作目录。

```sh
# Linux/macOS；Windows 将 ./server 替换为 server.exe
./server --services webui --bind 127.0.0.1:3000
./server --services server --bind 127.0.0.1:3000
./server --services all --bind 127.0.0.1:3000
```

含 WebUI 的两个目标使用同一种服务程序；省略 `--services` 时默认 `all`，并不因
产物目录命名为 `webui` 就变成仅 WebUI。要限制服务面，按上表显式传入模式。
纯 Server 程序省略该参数时默认 `server`。

含 WebUI 的程序支持三种启动方式。纯 `server` 制品只支持 `--services server`，
选择另外两种模式会明确失败，不悄悄变成仅后端。仅 WebUI 模式不提供游戏 API/WS，
访问页面的浏览器选择本地后端时，游戏在该浏览器的 Worker 执行。

默认保持回环监听；需要其他电脑访问时显式指定监听地址，例如
`--bind 0.0.0.0:3000`。`0.0.0.0` 是监听地址，不是供浏览器填写的 Server 地址；
浏览器应访问部署电脑的真实地址。也可使用既有
`STOCK_MARKET_GAME_SERVER_BIND_ADDR` 环境变量，显式 `--bind` 优先。
自定义资源目录使用 `--web-root <目录>`，并通过 `--help` 查看当前参数。

静态资源缺失、非法参数、端口占用或文件读取错误必须明确失败；不以空页面、假成功
或另一种服务模式掩盖异常。未知 API/WS 路径与缺失资源不会返回 HTML 入口冒充成功。

## 启动时选择引擎

- Desktop 的本地模式使用捆绑的原生引擎，不要求启动 HTTP Server。
- 浏览器本地模式使用访问者电脑上的 WASM 多线程 Worker，不在 WebUI 部署机模拟。
- 远程模式填写 Server 的 HTTP(S) 基地址；REST 请求和对应的 WS/WSS 通道由现有
`RemoteHost` 建立。地址可包含反向代理路径前缀，不包含账号密码、查询或片段。
- 生产脚本剔除构建机的宿主、地址和旧令牌环境变量；生产连接不采用 DEV 的
  `VITE_REMOTE_TOKEN` 覆盖新 Server 返回的会话凭据，不新增账号或认证产品。
- 正常启动先选择宿主，再读取一次日终快速档并建立会话；地址与模式不写入游戏档。
  运行中不提供无缝宿主迁移。失败或取消加载后重新选择也不能暗中重读快速槽。
- 生产构建不再靠 `VITE_ENGINE_HOST` 或 `VITE_REMOTE_BASE_URL` 固定模式和地址；
  开发环境值只能作为启动表单初值。明确的 E2E 构建路径不属于生产能力。
- 原生引擎（std-thread 运行时）的组线程等待默认启用**分级自旋**
  （`worker_recv_spin`——B-1'，视图内生战役）：消息密集期热态自旋
  免深 C-state 唤醒延迟（实测 A 口径 +5~9%）。**CPU 空转代价**：每
  个组线程在空闲窗内至多自旋 500μs/消息间隔（128 核机器 10 组 ≈10
  核间歇热）。设置 `ENGINE_SPIN_DISABLE=1` 关闭自旋，直接阻塞收件，
  未设置或设为 `0` 则允许自旋。`ENGINE_SPIN_US=<微秒>` 调档（默认 500——验证批
  250/500/1000 三档配对不敏感，依据见
  `agents/view-campaign/plans/seal-spread-wakeup-design.md` §4；
  **首次读取配置时，开关值超出 0/1、微秒数非法或溢出、任一变量编码非法都会显式 panic**）。
  WASM 路径不读取 `ENGINE_SPIN_*`；其组/交易部等待参数由 `init_wasm_wait` 显式设置。
  CI/容器注意：cgroup 限核环境自旋空转占比被放大，限核跑测试可用
  `ENGINE_SPIN_DISABLE=1`。

## 协议与浏览器约束

原生服务直接提供 HTTP + WS。HTTPS + WSS 可通过 TLS 反向代理接入，代理必须
正确转发 WebSocket Upgrade，并保留静态页面的 COOP/COEP 响应头。本轮没有
新增证书签发、账号系统、代理程序或公网认证网关，也不声称完成公网安全验收。

浏览器 WASM 多线程要求安全上下文、跨源隔离和 SharedArrayBuffer；静态服务
返回 `Cross-Origin-Opener-Policy: same-origin` 与
`Cross-Origin-Embedder-Policy: require-corp`，但响应头不能将普通局域网 HTTP
变成安全上下文。浏览器认可的回环 HTTP 或可信 HTTPS 可用于本地模式；不满足
条件时必须明确提示，不能偷偷降级为单线程或切换远程。

远程模式不依赖本地 WASM 多线程条件，但仍受浏览器证书、混合内容和跨源规则约束。
HTTP(S) 页面对应 WS/WSS 通道，不代表可以绕过浏览器限制。

## 验证范围

2026-10-02 已在 [GitHub Actions 第四轮](https://github.com/msuadOf/stock_market_game/actions/runs/36924009961)
完成 Linux / Windows / macOS 的九个原生产品/平台格编译、打包与 artifacts 上传，
代码提交为 `1a64212`。代表性短测与真实服务启动/HTTP/静态资源 smoke 通过；下载
实际 Windows、Linux、macOS 归档核对 SHA256、文件布局、可执行权限与平台文件头。
这不是 MSI/DMG 安装或真实 GUI 游戏旅程验收，也不包含发行者签名或公证。
首轮冷构建和平台兼容失败及分阶段修复过程见 [work-status.md](work-status.md)。

单元/契约短测验证参数规划、无 Node 的纯 Server 路径、静态路由、宿主启动选择和
错误边界。安装包实际安装/启动、平台运行库兼容、签名、公证及网络部署仍需要在
对应部署环境验证；三平台编译打包通过不等于这些完整发行验收已经完成。
上述原生服务批次未验证 HTTPS/WSS 反向代理与浏览器实际 WASM/SAB 游戏启动；其短测检查
原生服务的隔离响应头、静态资源以及启动策略边界，不冒充浏览器运行验收。

2026-10-02 静态 Pages 代码 `6ac55d8` 的 [Web 手动运行](https://github.com/msuadOf/stock_market_game/actions/runs/36989349279)
通过：只执行共享前端/静态包与缓存清理，原生矩阵正确跳过，未部署 Pages 或创建
Release。真实无隔离头浏览器短 smoke 使用两股票、七 NPC 及显式线程预算，验证
首次受控导航、子路径、SAB、本地 WASM 主 Worker 与 Rayon 池，并在清理后报告通过。
本地代表性短测、TypeScript、lint 与独立 diff 复审通过，未运行完整回归。
旧 actionlint 1.7.12 不识别官方 `queue: max`，仅该字段另以官方契约/短测复核；
GitHub 本次实际运行接受该字段，不把旧工具原始输出称为全绿。

下载的 ZIP（2,991,097 字节）与 tar.gz（2,985,221 字节）大小和 SHA-256 均匹配
manifest，归档中的 `build-info.json` 为完整 `6ac55d83c1e1e49208d5fe9f4df53f4515e0a9bc`，
入口指向 `/stock_market_game/assets/`，仅含静态资源，无 Server 程序。构建前 API
快照为 11 条、5,806,056,420 字节；构建收尾日志重新核对总量为
5,953,184,899 字节（5.95GB），均低于 10GB。当时尚未验证线上 Pages、完整标签
Release、默认两万 NPC 开局性能与 GUI 安装；后续验证见下文。

### 七入口、标签发布与线上 Pages 实测（2026-10-02）

七个产品按钮已合入默认分支并在 Actions 注册。当时普通 `main` 提交尚未触发自动运行。
[All 手动运行](https://github.com/msuadOf/stock_market_game/actions/runs/37002660650)
在 `5434928` 全绿：九组原生制品、静态 Web、共享前端及 Pages artifact 共十二份，
全部构建成功后复用本轮网页部署 Pages，没有创建手动 Release。

[测试标签运行](https://github.com/msuadOf/stock_market_game/actions/runs/37003891043)
最终全绿，发布 [test-20261002-115725](https://github.com/msuadOf/stock_market_game/releases/tag/test-20261002-115725)。
其源码为 `5434928995daf09ed99a2520673eaabbe6c75fc3`，十组分发清单、35 个 Release
资产齐全；独立读取 GitHub 资产数据，24 份安装包/归档的名称、大小及 SHA-256
均与发布清单一致。Windows 冷编译的两个受限阶段、两平台 CI/Clippy 均通过。

实测发现并修复两项问题：GitHub 改写中文安装包下载名；整 `target/` 缓存恢复旧
`target/distributions/web`。前者改为 ASCII 平台前缀并在公开草稿前核对服务器资产；
后者改为编译目录白名单和新缓存前缀。上面标签的首轮分发因旧缓存失败，删除确认
污染的缓存后仅重跑失败任务；没有重跑已通过的 CI，也没有移动标签或覆盖资产。
首个 `test-20261002-095644` 保留原始资产及下载名不一致的已知问题说明。

缓存修复源码 `c85e4cd` 的 Web [冷运行](https://github.com/msuadOf/stock_market_game/actions/runs/37007999489)
和 [热运行](https://github.com/msuadOf/stock_market_game/actions/runs/37008932059) 均全绿。
热运行日志确认新 WASM cache key `full match: true`、恢复成功，静态打包/Pages
部署仍成功。标签自动清理日志核对剩余十份默认分支缓存共 2,920,914,247 字节，
低于 10,000,000,000 字节；不把手动清理或冷构建冒充热缓存自动验证。

线上地址为 [股票模拟游戏](https://blog.msuad.top/stock_market_game/)，沿用仓库所有者
既有域名，未修改 DNS。最终浏览器定向验收确认 `build-info.json` 为完整
`c85e4cd517c19a35347c991fcaad67fc02a427fb`，HTTPS、安全上下文、首次访问隔离、
SAB、启动前零次快速档读取及本地游戏启动通过；一个主 Worker 加四个 Rayon Worker。
使用两股票/七 NPC 短 fixture，未证明默认两万 NPC 开局性能，也不替代三平台 GUI
安装、签名或公证验收。本轮本地仅运行相关短测、工作流语法检查和定向浏览器验收；
该日期的完整回归仅由当时的标签云端 CI 门禁执行；2026-10-03 起标签发布改为
直接构建，完整回归改由独立手动 CI 或本地验收运行。
