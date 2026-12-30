import { verifyStrategy } from "./new-game-strategy.ts";
import { useEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import type { SessionSetup } from "../types/engine.ts";
import { RemoteAuthClient, type RemoteLogin } from "../host/remote-auth.ts";
import type { RemoteMarketContext } from "../host/remote-market-context.ts";
import type { CredentialStore } from "../auth/credential-store.ts";
// B3 重集成裁剪注记：18725d07 在此 import parseSessionSeed（seed-draft.ts）
// 与 parseCompanySystemConfig（company/system-config.ts——公司线 B4 面）。
// 远程登录本质只需 setup+seed（战役计划 G4 裁剪裁决）；main 的
// config/session-seed.ts 只导出 createNewSessionSeed（无 parse 形态），
// seed 合法性由 server /api/new 校验。公司配置 draft 与 company_system
// 字段随 B4b（SessionSetup 公司字段族恢复）一并恢复。

interface RemoteLoginScreenProps {
  readonly baseUrl: string;
  readonly createCredentialStore: () => CredentialStore;
  readonly setup: SessionSetup;
  /** 可选异步解析器：创建共享市场前向远程后端校验并生成权威 SessionSetup。 */
  readonly resolveSetup?: () => Promise<SessionSetup>;
  readonly seed: string;
  /** B4b 恢复点：公司配置 draft（18725d07 传给 parseCompanySystemConfig）。 */
  readonly companySystemDraft?: string;
  readonly creationSettings?: ReactNode;
  readonly onConnected: (token: string, context: RemoteMarketContext, created: boolean) => void;
  readonly onBack: () => void;
}

export function RemoteLoginScreen({ baseUrl, setup, resolveSetup, seed, creationSettings, onConnected, onBack, createCredentialStore }: RemoteLoginScreenProps) {
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [remember, setRemember] = useState(false);
  const [login, setLogin] = useState<RemoteLogin | null>(null);
  const [markets, setMarkets] = useState<RemoteMarketContext[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [confirmedRejoin, setConfirmedRejoin] = useState<string | null>(null);
  const [confirmCreate, setConfirmCreate] = useState(false);
  const [confirmClear, setConfirmClear] = useState(false);
  const credentialStore = useRef<CredentialStore | null>(null);
  const epoch = useRef(0);
  const active = useRef(false);
  const restoreSavedLogin = useRef(restore);
  restoreSavedLogin.current = restore;

  useEffect(() => {
    epoch.current += 1;
    setLogin(null);
    setMarkets(null);
    setError(null);
    setBusy(false);
    setPassword("");
    setConfirmedRejoin(null);
    setConfirmCreate(false);
    setConfirmClear(false);
    active.current = false;
    void restoreSavedLogin.current(false);
    return () => { epoch.current += 1; credentialStore.current?.cancelPending(); };
  }, [baseUrl]);

  function storage(): CredentialStore {
    if (credentialStore.current === null) credentialStore.current = createCredentialStore();
    return credentialStore.current;
  }

  async function run(operation: (client: RemoteAuthClient, isCurrent: () => boolean) => Promise<void>) {
    if (active.current) return;
    active.current = true;
    setBusy(true);
    setError(null);
    const operationEpoch = epoch.current;
    const isCurrent = () => epoch.current === operationEpoch;
    try { await operation(new RemoteAuthClient(baseUrl), isCurrent); }
    catch (failure) {
      if (isCurrent()) setError(failure instanceof Error ? failure.message : "remote-login 发生未知错误，请反馈");
    } finally {
      if (isCurrent()) { active.current = false; setBusy(false); setPassword(""); }
    }
  }

  async function authenticate(kind: "login" | "register" | "guest") {
    await run(async (client, isCurrent) => {
      const authenticated = kind === "login" ? await client.login(username, password) : kind === "register" ? await client.register(username, password) : await client.guest();
      if (!isCurrent()) return;
      setLogin(authenticated);
      if (remember) {
        await storage().save({ ...authenticated, server: client.baseUrl }, isCurrent);
        if (!isCurrent()) return;
      }
      const available = await client.markets(authenticated.token);
      if (isCurrent()) setMarkets(available);
    });
  }

  function submit(event: FormEvent<HTMLFormElement>) { event.preventDefault(); void authenticate("login"); }

  function restore(required = true) {
    void run(async (client, isCurrent) => {
      const stored = await storage().load(client.baseUrl);
      if (!isCurrent()) return;
      if (stored === null) {
        if (required) throw new Error("此 Server 没有记住的登录；请明确选择账号登录或创建匿名身份");
        return;
      }
      const subject = await client.me(stored.token);
      if (!isCurrent()) return;
      if (subject.subject_id !== stored.subject.subject_id) throw new Error("已记住的 credential 与主体不一致，请明确清除并反馈 remote-login");
      setLogin({ subject, token: stored.token });
      setRemember(true);
      const available = await client.markets(stored.token);
      if (isCurrent()) setMarkets(available);
    });
  }

  function refresh() {
    if (login === null) return;
    void run(async (client, isCurrent) => {
      const available = await client.markets(login.token);
      if (isCurrent()) { setMarkets(available); setConfirmedRejoin(null); }
    });
  }

  function join(context: RemoteMarketContext) {
    if (login === null) return;
    void run(async (client, isCurrent) => {
      const joined = await client.join(login.token, context, confirmedRejoin === context.session_id);
      if (!isCurrent()) return;
      if (joined.member === null || joined.needs_rejoin) throw new Error("Server 未确认当前主体的资金账户，请刷新市场列表并反馈 remote-login");
      onConnected(login.token, joined, false);
    });
  }

  function create() {
    if (login === null || !confirmCreate) return;
    void run(async (client, isCurrent) => {
      const resolvedSetup = resolveSetup !== undefined ? await resolveSetup() : setup;
      if (!isCurrent()) return;
      const created = await client.create(login.token, resolvedSetup, seed);
      if (!isCurrent()) return;
      if (created.member === null || created.needs_rejoin || !created.can_control) throw new Error("Server 未返回创建者的资金账户与市场控制能力，请刷新市场列表并反馈 remote-login");
      try {
        verifyStrategy(created.setup, resolvedSetup.config.strategy_mode === undefined ? "real" : resolvedSetup.config.strategy_mode);
      } catch (failure) {
        setMarkets(null);
        setConfirmCreate(false);
        const reason = failure instanceof Error ? failure.message : String(failure);
        throw new Error(`${reason}共享市场可能已创建，请先刷新市场列表核实，避免重复创建。`);
      }
      onConnected(login.token, created, true);
    });
  }

  function logout() {
    if (login === null) return;
    void run(async (client, isCurrent) => {
      await client.logout(login.token);
      if (!isCurrent()) return;
      setLogin(null);
      setMarkets(null);
      if (remember) await storage().remove(client.baseUrl, isCurrent);
    });
  }

  return <main className="startup-menu remote-login-screen" aria-labelledby="remote-login-title">
    <h1 id="remote-login-title">远程 Server · 登录与选择市场</h1>
    <p className="remote-login-lead">远程交易模拟和日终存档由 Server 负责；登录不发放资金，不加载或创建市场。</p>
    <p className="remote-login-note">HTTP 不提供传输保密，公网请使用 HTTPS。记住登录只把 Bearer credential 保存到此浏览器独立的 IndexedDB 登录库，按 Server 隔离，不保存密码或市场状态；同源脚本仍能访问，请勿在不可信设备使用。</p>
    {login === null ? <div className="remote-login-card">
      <form onSubmit={submit} className="remote-login-form">
        <fieldset disabled={busy} className="remote-login-fieldset">
          <legend>账号登录／注册</legend>
          <div className="remote-login-fields">
            <label><span>用户名</span><input autoComplete="username" value={username} onChange={(event) => setUsername(event.currentTarget.value)} maxLength={64} required /></label>
            <label><span>密码</span><input type="password" autoComplete="current-password" value={password} onChange={(event) => setPassword(event.currentTarget.value)} required /></label>
          </div>
          <p className="remote-login-hint">用户名：1—64 个 ASCII 字母、数字、下划线或短横线；密码：8—1024 个 UTF-8 字节。</p>
          <label className="remote-login-check"><input type="checkbox" checked={remember} onChange={(event) => setRemember(event.currentTarget.checked)} />记住登录</label>
          <p className="remote-login-hint">不勾选则此次 credential 仅留在内存；已有记住的 credential 需使用下方按钮显式清除。</p>
          <div className="startup-actions">
            <button type="submit" className="startup-primary">登录</button>
            <button type="button" onClick={() => void authenticate("register")}>注册并登录</button>
          </div>
        </fieldset>
      </form>
      <div className="remote-login-divider" />
      <p className="remote-login-hint">匿名身份与账号一样拥有独立持仓。匿名 credential 丢失或退出后无法恢复该身份及持仓；不记住登录时关闭页面即丢失，创建新匿名身份不会恢复原资产。</p>
      <div className="startup-actions">
        <button type="button" className="startup-primary" disabled={busy} onClick={() => void authenticate("guest")}>明确创建匿名身份并登录</button>
        <button type="button" disabled={busy} onClick={() => restore()}>重新读取已记住的登录</button>
      </div>
    </div> : <div className="remote-login-card">
      <p>已登录：<strong>{login.subject.username === null ? "匿名主体" : login.subject.username}</strong>。公开市场无需邀请码；加入已有市场不会为您暗建独立市场。</p>
      {login.subject.username === null && <p className="remote-login-hint">匿名 credential 丢失或退出后无法恢复身份及持仓，请谨慎操作。</p>}
      <div className="startup-actions">
        <button type="button" disabled={busy} onClick={refresh}>刷新市场列表</button>
        <button type="button" disabled={busy} onClick={logout}>退出当前登录（撤销 credential，不删除持仓）</button>
      </div>
      {markets === null ? <p className="remote-login-hint">市场列表尚未成功读取，请点击刷新；不会自动创建新市场。</p> : markets.length === 0 ? <div className="remote-login-create">
        <p className="remote-login-hint">Server 当前没有活动市场。创建会建立整个共享市场并授予创建者市场控制能力与本人交易账户，不是只创建个人视图；之后的设置、暂停、重置和加载存档会影响所有玩家。</p>
        {creationSettings}
        <label className="remote-login-check"><input type="checkbox" disabled={busy} checked={confirmCreate} onChange={(event) => setConfirmCreate(event.currentTarget.checked)} />确认创建共享市场并理解全局影响</label>
        <div className="startup-actions">
          <button type="button" className="startup-primary" disabled={busy || !confirmCreate} onClick={create}>创建共享市场</button>
        </div>
      </div> : <ul className="remote-market-list">{markets.map((context) => <li key={context.session_id} className="remote-market-item">
        <p>市场 <strong>{context.session_id}</strong> · generation {context.generation} · {context.can_control ? "拥有市场控制能力" : "仅本人交易能力（加入后）"}</p>
        {context.needs_rejoin && <>
          <p className="remote-login-hint">此身份在当前市场没有资金账户，可能首次加入或未出现在加载的日终存档中。必须本人确认加入／重新加入，才按当前市场设置发放一次初始资金；不会恢复旧余额或持仓。已有控制能力保持独立。</p>
          <label className="remote-login-check"><input type="checkbox" disabled={busy} checked={confirmedRejoin === context.session_id} onChange={(event) => setConfirmedRejoin(event.currentTarget.checked ? context.session_id : null)} />确认重新加入此市场</label>
        </>}
        <div className="startup-actions">
          <button type="button" className="startup-primary" disabled={busy || (context.needs_rejoin && confirmedRejoin !== context.session_id)} onClick={() => join(context)}>{context.member !== null ? "进入已有账户" : context.needs_rejoin ? "确认重新加入并进入" : "加入公开市场"}</button>
          {context.can_control && context.member === null && <button type="button" disabled={busy} onClick={() => onConnected(login.token, context, false)}>仅进入公共市场／控制（不创建资金账户）</button>}
        </div>
      </li>)}</ul>}
    </div>}
    <div className="remote-login-footer">
      <p className="remote-login-hint">清除已记住的 credential 后，匿名身份在关闭页面时将无法恢复；此操作不撤销 Server 登录，也不删除市场持仓。</p>
      <label className="remote-login-check"><input type="checkbox" disabled={busy} checked={confirmClear} onChange={(event) => setConfirmClear(event.currentTarget.checked)} />确认理解匿名身份无法恢复的风险并清除记住的凭据</label>
      <div className="startup-actions">
        <button type="button" disabled={busy || !confirmClear} onClick={() => void run(async (client, isCurrent) => { await storage().remove(client.baseUrl, isCurrent); if (isCurrent()) { setConfirmClear(false); setRemember(false); } })}>清除此 Server 已记住的 credential（不撤销 Server 登录）</button>
        <button type="button" onClick={() => { epoch.current += 1; credentialStore.current?.cancelPending(); onBack(); }}>返回启动选择（不撤销 Server 登录）</button>
      </div>
    </div>
    {busy && <p role="status" className="remote-login-hint">正在联系 Server 或登录存储，请稍候。</p>}
    {error !== null && <pre role="alert" aria-live="assertive">{error}</pre>}
  </main>;
}
