import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "vitest";

const source = readFileSync(new URL("../App.tsx", import.meta.url), "utf8");
const lifecycle = readFileSync(new URL("./useSessionHostLifecycle.ts", import.meta.url), "utf8");
const hostStartup = readFileSync(new URL("../host/session-startup.ts", import.meta.url), "utf8");
const controls = readFileSync(new URL("./session-control-commands.ts", import.meta.url), "utf8");
const root = readFileSync(new URL("./AppRoot.tsx", import.meta.url), "utf8");

test("受控浏览器验收保留受控单步；WASM 线程池参数已随 rayon 退役移除", { timeout: 10000 }, () => {
  assert.match(hostStartup, /enableE2EStepping: tradingE2EMode/);
  assert.doesNotMatch(lifecycle, /threadCount/);
});

test("外层 App 先选择，再挂载游戏；一次读档源在外层生命周期共享", () => {
  const app = root.slice(root.indexOf("export function AppRoot"));
  const shell = source.slice(source.indexOf("function AppShell("), source.indexOf("function App("));
  assert.ok(app.includes("new InitialSaveSource<StrictSaveEnvelope>()"));
  assert.equal(shell.includes("new InitialSaveSource"), false);
  assert.ok(app.indexOf("<StartupScreen") < app.indexOf("renderShell("));
  const appWrapper = source.slice(source.indexOf("<AppRoot renderShell="), source.indexOf("export default App;"));
  assert.match(appWrapper, /<MarketRuntimeProvider autoOrderManagerRef=\{props\.autoOrderMgrRef\} setNotice=\{props\.setNotice\} hostRef=\{props\.hostRef\}>/);
  assert.match(appWrapper, /<AppShell \{\.\.\.props\} persistence=\{persistence\} startup=\{startup\} \/>/);
  assert.ok(appWrapper.indexOf("<MarketRuntimeProvider") < appWrapper.indexOf("<AppShell {...props} persistence={persistence} startup={startup} />"));
  assert.ok(appWrapper.indexOf("</MarketRuntimeProvider>") > appWrapper.indexOf("<AppShell {...props} persistence={persistence} startup={startup} />"), "Provider 必须包住 AppShell，不能成为其同级节点");
  assert.match(app, /initialSaveSourceRef,/);
  assert.match(app, /startupTarget,/);
});

test("WASM 校验在快速槽读取和 Worker 创建前，远程地址显式传入宿主", () => {
  const initialization = lifecycle.slice(lifecycle.indexOf("let ownedHost"), lifecycle.indexOf("export interface SessionHostPlatform"));
  const adapter = readFileSync(new URL("../host/session-host-adapter.ts", import.meta.url), "utf8");
  const environmentCheck = initialization.indexOf("hostSession.checkEnvironment()");
  assert.ok(environmentCheck >= 0);
  assert.ok(environmentCheck < initialization.indexOf("initialSaveSourceRef.current.read("));
  assert.ok(environmentCheck < initialization.indexOf("await hostSession.createHost("));
  assert.match(adapter, /if \(target.kind === "wasm"\) options.checkWasmEnvironment/);
  assert.match(hostStartup, /checkWasmEnvironment: \(\) => assertWasmEnvironment\(browserWasmEnvironment\(\)\)/);
  assert.match(hostStartup, /return attachRemoteHost\(startupTarget.baseUrl, startupTarget.market.token, startupTarget.market.context\)/);
  assert.doesNotMatch(initialization, /VITE_ENGINE_HOST|VITE_REMOTE_BASE_URL/);
});

test("公共启动生命周期不识别 WASM 内存票据、错误或平台分支", () => {
  assert.doesNotMatch(lifecycle, /WasmDocumentMemory|WasmMemoryAdmission|WasmMemoryStorageError|startupTarget\.kind[^\n]*"wasm"/);
});

test("加载和失败可以结束当前启动并重选，普通设置不重建宿主", () => {
  assert.match(source, /onClick=\{selectHost\}/);
  assert.ok(source.includes("void onSelectHost(stopStartupRef.current)"));
  assert.match(source, /role="status"[^>]*>正在加载行情引擎/);
  assert.match(lifecycle, /\[sessionSetup, startupTarget, pausePreferencesReady, refreshPlayerOrders, setIndicatorCalculator\]/);
  assert.ok(lifecycle.includes("releaseOwnedHost();"));
  assert.ok(lifecycle.includes("autoOrderMgrRef.current = null"));
  assert.doesNotMatch(source, /localStorage\.setItem\([^\n]*(?:mode|startupTarget)/);
});

test("重选先关闭当前实例并等待外层日终屏障，显式新局配置跨 Shell 共享", () => {
  const app = root.slice(root.indexOf("export function AppRoot"));
  const shell = source.slice(source.indexOf("function AppShell("), source.indexOf("function App("));
  assert.ok(app.includes("new DayEndPersistence()"));
  assert.equal(shell.includes("new DayEndPersistence()"), false);
  assert.match(app, /dayEndPersistenceRef,/);
  assert.match(app, /sessionSetup, setSessionSetup,/);
  const returning = app.slice(app.indexOf("const returnToStartup"), app.indexOf("if (startupTarget === null)"));
  assert.ok(returning.indexOf("stopSession()") < returning.indexOf("dayEndPersistenceRef.current.invalidate()"));
  assert.ok(returning.indexOf("await dayEndPersistenceRef.current.idle()") < returning.indexOf("setStartupTarget(null)"));
  assert.ok(shell.includes("companyCoordinatorRef.current?.dispose()"));
  assert.ok(shell.includes("stopStartupRef, returningToStartupRef"));
  assert.ok(lifecycle.includes("options.returningToStartupRef.current"));
});

test("已清理宿主的晚到更新和失败不能修改下一次启动的状态", () => {
  const initialization = lifecycle.slice(lifecycle.indexOf("let ownedHost"), lifecycle.indexOf("export interface SessionHostPlatform"));
  assert.ok(initialization.includes("!cancelled && host === hostRef.current ? hostUpdateRef.current(update) : false"));
  assert.ok(initialization.includes("if (!cancelled && host === hostRef.current) fatalHostErrorRef.current(failure)"));
  assert.equal((controls.match(/if \(host === this\.ports\.hostRef\.current\) this\.ports\.onFatal\(failure\)/g) ?? []).length, 2);
  assert.match(source, /onFatal: \(failure\) => fatalHostErrorRef\.current\(failure\)/);
});

test("重选后即使 Redux 留有旧行情，也必须等待当前宿主的权威基线", () => {
  assert.ok(source.includes("const [hostBaselineReady, setHostBaselineReady] = useState(false)"));
  assert.ok(lifecycle.includes("options.setHostBaselineReady(false)"));
  const baseline = source.slice(source.indexOf("onBaseline("), source.indexOf("onApplied("));
  assert.ok(baseline.indexOf("setHostBaselineReady(true)") > baseline.indexOf("installBaselineRef.current(protocolState)"));
  assert.ok(source.includes("if (!ready || !hostBaselineReady || !hasSnapshot)"));
});

test("Memory重载前的黄带notice必须在实际loading返回分支可见", { timeout: 10000 }, () => {
  const start = source.indexOf("if (!ready || !hostBaselineReady || !hasSnapshot)");
  const end = source.indexOf("const currentSpeedMetrics", start);
  assert.ok(start > 0 && end > start, "锁定实际 App loading 分支");
  const loading = source.slice(start, end);
  assert.match(loading, /notice\s*!==\s*null[\s\S]*role="status"[\s\S]*aria-live="polite"[\s\S]*\{notice\}/, "Memory yellow notice必须在加载UI实际渲染，双rAF不能代替可见内容");
});

test("远程地址选择后先登录，再以服务端市场上下文连接宿主", () => {
  assert.ok(root.indexOf("<RemoteLoginScreen") >= 0);
  assert.ok(root.indexOf("<RemoteLoginScreen") < root.indexOf("renderShell({"));
  assert.match(root, /onConnected=\{\(token, context, created\)/);
  assert.match(hostStartup, /return attachRemoteHost\(startupTarget.baseUrl,/);
  assert.doesNotMatch(hostStartup, /return createRemoteHost\(/);
});

test("无共享市场控制权时桌面／移动倍速及暂停按钮禁用，并且命令端拒绝调用", () => {
  assert.match(source, /const canControlMarket = startupTarget.kind !== "remote" \|\| startupTarget.market\?\.context.can_control === true/);
  assert.match(source, /className="speed-select" disabled=\{!canControlMarket\}/);
  assert.match(source, /className="simulation-button" disabled=\{!canControlMarket\}/);
  assert.match(source, /if \(canControlMarket\) void sessionControls.toggleRunning\(\)/);
  assert.match(source, /if \(canControlMarket\) void sessionControls.setSpeed\(value\)/);
  assert.match(source, /pausePreferencesPending=\{!canControlMarket \|\| pausePreferences.pending\}/);
  assert.match(source, /<ConnectedMobileDetail[^>]+marketControlsDisabled=\{!canControlMarket\}/);
  const mobileConnection = readFileSync(new URL("./LocalRefreshViews.tsx", import.meta.url), "utf8");
  assert.match(mobileConnection, /<MobileStockDetail[\s\S]+marketControlsDisabled=\{props.marketControlsDisabled\}/);
});

test("共享市场不显示本地快速槽，只有控制者可显式导入档案文件", () => {
  assert.match(source, /startupTarget.kind === "remote" \? <section [^>]+aria-label="共享市场管理"/);
  assert.match(source, /onLoad=\{startupTarget.kind === "remote" \? undefined : \(\) => void handleLoad\(\)\}/);
  assert.match(source, /if \(canControlMarket\) void handleLoadFile\(\)/);
  assert.match(source, /loadDisabled=\{!canControlMarket\}/);
  const panel = readFileSync(new URL("./LocalRefreshViews.tsx", import.meta.url), "utf8");
  assert.match(panel, /props.onLoad !== undefined \? <button [^>]+onClick=\{props.onLoad\}/);
  assert.match(panel, /disabled=\{props.loadDisabled\} onClick=\{props.onLoadFile\}/);
});
