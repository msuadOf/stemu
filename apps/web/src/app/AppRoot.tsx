import type { CredentialStore } from "../auth/credential-store.ts";
import { createNewSessionSeed } from "../config/session-seed.ts";
import { RemoteLoginScreen } from "./RemoteLoginScreen.tsx";
import { useCallback, useEffect, useMemo, useRef, useState, type Dispatch, type MutableRefObject, type ReactElement, type SetStateAction } from "react";
import { advancedSettingsSummary } from "./advanced-settings-summary.ts";
import { reportFrequencyDraftOf } from "./new-game-setup.ts";
import { companyDraftOf } from "../config/company-default-preset.ts";
import { DEFAULT_SETUP } from "../config/defaults";
import type { AutoOrderManager } from "../components/auto-order-manager.ts";
import { SetupSchemaForm } from "../components/SetupSchemaForm.tsx";
import { WasmEngineStatusBar } from "../components/WasmEngineStatusBar.tsx";
import { useNewGameForm } from "./new-game-strategy.ts";
import type { EngineHost } from "../host/engine-host.ts";
import type { HostFailure } from "../host/host-update.ts";
import {
  getPagesEngineProgress,
  subscribePagesEngineProgress,
  type PagesEngineProgress,
} from "../host/pages-engine.ts";
import {
  createRemoteSetupSchemaClient,
  createTauriSetupSchemaClient,
  createWasmSetupSchemaClient,
  type SetupSchemaClient,
} from "../host/setup-schema-client.ts";
import { initialStartupTarget, isDesktopShell, type StartupMode, type StartupTarget } from "../host/startup-policy.ts";
import { DayEndPersistence } from "../save/day-end-persistence.ts";
import { InitialSaveSource } from "../save/session-replacement.ts";
import type { InitialArchive } from "../save/quick-start.ts";
import { clearAutoOrders, setRunning, store } from "../store/store.ts";
import type { SessionSetup } from "../types/engine.ts";
import { HostSpawnFailureReport } from "./HostStatusViews.tsx";
import { TRADING_E2E_MODE } from "../host/runtime-mode.ts";
import { PRE_SIMULATION_DAYS } from "./pre-simulation.ts";
import { StartupScreen, type StartupArchive } from "./StartupScreen.tsx";

const INITIAL_SESSION_SETUP: SessionSetup = TRADING_E2E_MODE
  ? {
      ...DEFAULT_SETUP,
      npcs: { ...DEFAULT_SETUP.npcs, retail_count: 0, inst_count: 0, hot_count: 0 },
      float_allocation: { between_kinds: "Random", within_kind: "Random" },
      ticks_per_day: 30,
      auction_ticks: 9,
      closing_auction_ticks: 3,
    }
  : DEFAULT_SETUP;

export interface AppRootShellProps {
  startupTarget: StartupTarget;
  initialSaveSourceRef: MutableRefObject<InitialSaveSource<InitialArchive>>;
  dayEndPersistenceRef: MutableRefObject<DayEndPersistence>;
  sessionSetup: SessionSetup;
  preSimulationDays?: number;
  setSessionSetup: Dispatch<SetStateAction<SessionSetup>>;
  returningToStartup: boolean;
  returningToStartupRef: MutableRefObject<boolean>;
  startupReturnError: string | null;
  onSpawnFailure: (failure: HostFailure) => void;
  onSelectHost: (stopSession: () => Promise<void>) => Promise<void>;
  autoOrderMgrRef: MutableRefObject<AutoOrderManager | null>;
  hostRef: MutableRefObject<EngineHost | null>;
  notice: string | null;
  setNotice: Dispatch<SetStateAction<string | null>>;
}

export interface StartupSelectionPort {
  archive?: StartupArchive;
  selectTarget(mode: StartupMode, remoteAddress: string): StartupTarget;
  /** 可选注入的本地初始化 Schema 客户端（默认按桌面/浏览器自动选择 Tauri 或 WASM 后端）。 */
  setupSchemaClient?: SetupSchemaClient;
  /** 可选注入的远程初始化 Schema 客户端工厂（默认连接远程 Server /api/setup-schema）。 */
  createRemoteSetupClient?: (baseUrl: string) => SetupSchemaClient;
}

function SetupSchemaPanel({
  form,
  localPreview,
  onInteraction,
}: {
  readonly form: ReturnType<typeof useNewGameForm>;
  readonly localPreview?: SessionSetup;
  readonly onInteraction?: () => void;
}) {
  const [engineProgress, setEngineProgress] = useState<PagesEngineProgress>(() =>
    getPagesEngineProgress(),
  );
  useEffect(() => {
    if (!form.loading) return;
    return subscribePagesEngineProgress(setEngineProgress);
  }, [form.loading]);

  if (form.loading) {
    const statusText =
      engineProgress.phase === "downloading" || engineProgress.phase === "compiling"
        ? engineProgress.message
        : "正在从后端加载初始化设置选项…";
    return (
      <section className="startup-new-game-settings" aria-label="新游戏设置">
        {localPreview && form.schema === null && (
          <div role="group" aria-label="本地基础配置预览">
            <p>本地基础配置预览，实际选项以加载完成后的表单为准。</p>
            <p>模拟起始日期：{localPreview.start_date}</p>
            <p>{advancedSettingsSummary(reportFrequencyDraftOf(localPreview), companyDraftOf(localPreview))}</p>
          </div>
        )}
        <p className="setup-schema-status" role="status">
          {statusText}
        </p>
        <button type="button" className="startup-secondary-button" onClick={form.reload}>
          重新加载
        </button>
      </section>
    );
  }
  if (form.loadError !== null) {
    return (
      <section className="startup-new-game-settings" aria-label="新游戏设置">
        <div role="alert" className="setup-schema-field-error">
          加载初始化设置选项失败：{form.loadError}
        </div>
        <button type="button" onClick={form.reload}>
          重新加载选项
        </button>
      </section>
    );
  }
  if (form.schema === null) return null;
  return (
    <>
      <fieldset className="startup-initialization">
        <legend>NPC 交易策略</legend>
        <label><input type="radio" name="strategy-mode" checked={form.mode === "real"}
          onChange={() => { form.setMode("real"); onInteraction?.(); }} />Real · 拟真多角色</label>
        <label><input type="radio" name="strategy-mode" checked={form.mode === "simple"}
          onChange={() => { form.setMode("simple"); onInteraction?.(); }} />Simple · 双账户做市与噪声</label>
        <p aria-live="polite">{form.mode === "real"
          ? "机构、散户和游资分别决策。策略只在新局生效，读档沿用原策略。"
          : "每只股票分配 1 个机构账户和 1 个散户账户。游资账户和权重均为 0，ETF、平准基金和公司系统关闭。切回 Real 可恢复这些设置。"}</p>
      </fieldset>
      <SetupSchemaForm
        schema={form.schema}
        values={form.values}
        fieldErrors={form.fieldErrors}
        onChange={(fieldId, value) => {
          form.setFieldValue(fieldId, value);
          onInteraction?.();
        }}
        onApplyPreset={(patch) => {
          form.applyPreset(patch);
          onInteraction?.();
        }}
      />
    </>
  );
}

/** 启动选择与重选状态机；游戏 Shell 通过 renderShell 注入，避免外层测试装载整棵 UI 模块图。 */
export function AppRoot({ renderShell, createCredentialStore, startup }: { renderShell: (props: AppRootShellProps) => ReactElement; createCredentialStore(): CredentialStore; startup: StartupSelectionPort }) {
  const [spawnFailures, setSpawnFailures] = useState<readonly HostFailure[]>([]);
  const onSpawnFailure = useCallback((failure: HostFailure) => {
    setSpawnFailures((visible) => [...visible, failure]);
  }, []);
  const dismissSpawnFailures = useCallback(() => setSpawnFailures([]), []);
  const initialSaveSourceRef = useRef(new InitialSaveSource<InitialArchive>());
  const dayEndPersistenceRef = useRef(new DayEndPersistence());
  const [sessionSetup, setSessionSetup] = useState<SessionSetup>(INITIAL_SESSION_SETUP);
  const [fullInitialization, setFullInitialization] = useState(false);
  const [days, setDays] = useState<number>(PRE_SIMULATION_DAYS[0]);
  // 仅绑定本次明确提交的新局。读档、重新选宿主和局内再次创建时不能重复预演。
  const [preview, setPreview] = useState<{ setup: SessionSetup; days: number } | null>(null);
  const returningToStartupRef = useRef(false);
  const [returningToStartup, setReturningToStartup] = useState(false);
  const [startupReturnError, setStartupReturnError] = useState<string | null>(null);
  const [startupTarget, setStartupTarget] = useState<StartupTarget | null>(() => initialStartupTarget(import.meta.env.MODE));
  const [remoteSeed, setRemoteSeed] = useState<string | null>(null);
  const [startupMode, setStartupMode] = useState<StartupMode>(import.meta.env.DEV && import.meta.env.VITE_ENGINE_HOST === "remote" ? "remote" : "local");
  const [remoteAddress, setRemoteAddress] = useState(import.meta.env.DEV ? import.meta.env.VITE_REMOTE_BASE_URL ?? "" : "");
  const [startupError, setStartupError] = useState<string | null>(null);
  const autoOrderMgrRef = useRef<AutoOrderManager | null>(null);
  const hostRef = useRef<EngineHost | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const localSetupClient = useMemo<SetupSchemaClient | null>(() => {
    if (startupTarget !== null || startupMode !== "local") return null;
    if (startup.setupSchemaClient !== undefined) return startup.setupSchemaClient;
    return isDesktopShell(globalThis)
      ? createTauriSetupSchemaClient()
      : createWasmSetupSchemaClient();
  }, [startupTarget, startupMode, startup.setupSchemaClient]);

  const remoteBaseUrl =
    startupTarget !== null && startupTarget.kind === "remote" && startupTarget.market === undefined
      ? startupTarget.baseUrl
      : null;

  const customRemoteSetupClientFactory = startup.createRemoteSetupClient;
  const remoteSetupClient = useMemo<SetupSchemaClient | null>(() => {
    if (remoteBaseUrl === null) return null;
    if (customRemoteSetupClientFactory !== undefined) {
      return customRemoteSetupClientFactory(remoteBaseUrl);
    }
    return createRemoteSetupSchemaClient(remoteBaseUrl);
  }, [remoteBaseUrl, customRemoteSetupClientFactory]);

  const localSetupForm = useNewGameForm(localSetupClient);
  const remoteSetupForm = useNewGameForm(remoteSetupClient);

  const returnToStartup = useCallback(async (stopSession: () => Promise<void>) => {
    if (returningToStartupRef.current) return;
    returningToStartupRef.current = true;
    setReturningToStartup(true);
    setStartupReturnError(null);
    try {
      await stopSession();
      store.dispatch(setRunning(false));
      dayEndPersistenceRef.current.invalidate();
      await dayEndPersistenceRef.current.idle();
      store.dispatch(clearAutoOrders());
      setNotice(null);
      setPreview(null);
      setStartupTarget(null);
    } catch (failure) {
      setStartupReturnError(`返回启动选择失败：${failure instanceof Error ? failure.message : String(failure)}；尚未开始下一局，请反馈此错误或重新打开应用。`);
    } finally {
      returningToStartupRef.current = false;
      setReturningToStartup(false);
    }
  }, []);

  if (startupTarget === null) {
    return (
      <HostSpawnFailureReport failures={spawnFailures} onDismiss={dismissSpawnFailures}>
        <StartupScreen
          archive={startup.archive}
          mode={startupMode}
          remoteAddress={remoteAddress}
          error={startupError}
          developmentHint={import.meta.env.DEV && (import.meta.env.VITE_ENGINE_HOST !== undefined || import.meta.env.VITE_REMOTE_BASE_URL !== undefined)}
          engineStatusBar={<WasmEngineStatusBar onRetry={localSetupForm.reload} />}
          fullInitialization={!isDesktopShell(globalThis) && fullInitialization}
          newGameSettings={<>
            {!isDesktopShell(globalThis) && <fieldset className="startup-initialization">
              <legend>行情初始化方式</legend>
              <label><input type="radio" name="initialization-mode" checked={!fullInitialization}
                onChange={() => setFullInitialization(false)} />快速初始化</label>
              <label><input type="radio" name="initialization-mode" checked={fullInitialization}
                onChange={() => setFullInitialization(true)} />全量初始化</label>
              {fullInitialization ? <>
                <label>预模拟交易日数
                  <select aria-label="预模拟交易日数" value={days} onChange={event => setDays(Number(event.currentTarget.value))}>
                    {PRE_SIMULATION_DAYS.map(value => <option key={value} value={value}>{value} 个交易日</option>)}
                  </select>
                </label>
                <p>先随机生成前史，再从所选日期开始逐日撮合。保留成交行情、账户和公司变化，在下一交易日盘前暂停。</p>
                <p>大规模市场可能耗时数小时。请保持页面可见，可中途取消。完成后会替换本地日终存档。</p>
              </> : <p>随机生成 360 根历史日 K，从所选日期开始。</p>}
            </fieldset>}
            <SetupSchemaPanel
              form={localSetupForm}
              localPreview={INITIAL_SESSION_SETUP}
              onInteraction={() => setStartupError(null)}
            />
          </>}
          onModeChange={(mode) => { setStartupMode(mode); setStartupError(null); }}
          onAddressChange={(address) => { setRemoteAddress(address); setStartupError(null); }}
          onStart={(choice) => {
            try {
              const target = startup.selectTarget(startupMode, remoteAddress);
              setStartupError(null);
              if (target.kind === "remote") {
                setRemoteSeed(createNewSessionSeed().toString());
                setStartupTarget(target);
                return;
              }
              initialSaveSourceRef.current = new InitialSaveSource<InitialArchive>();
              if (choice === "new") {
                void localSetupForm.resolve(INITIAL_SESSION_SETUP).then(
                  (nextSetup) => {
                    initialSaveSourceRef.current.reset();
                    setPreview(target.kind === "wasm" && fullInitialization ? { setup: nextSetup, days } : null);
                    setSessionSetup(nextSetup);
                    setStartupTarget(target);
                  },
                  (startupFailure: unknown) => {
                    setStartupError(startupFailure instanceof Error ? startupFailure.message : String(startupFailure));
                  },
                );
                return;
              }
              setStartupTarget(target);
            } catch (startupFailure) {
              setStartupError(startupFailure instanceof Error ? startupFailure.message : String(startupFailure));
            }
          }}
        />
      </HostSpawnFailureReport>
    );
  }

  if (startupTarget.kind === "remote" && startupTarget.market === undefined) {
    if (remoteSeed === null) throw new Error("远程市场创建选项缺少种子");
    return (
      <HostSpawnFailureReport failures={spawnFailures} onDismiss={dismissSpawnFailures}>
        <RemoteLoginScreen
          createCredentialStore={createCredentialStore}
          baseUrl={startupTarget.baseUrl}
          setup={sessionSetup}
          resolveSetup={() => remoteSetupForm.resolve(INITIAL_SESSION_SETUP)}
          seed={remoteSeed}
          creationSettings={<SetupSchemaPanel form={remoteSetupForm} />}
          onConnected={(token, context, created) => setStartupTarget({ ...startupTarget, market: { token, context, created } })}
          onBack={() => setStartupTarget(null)}
        />
      </HostSpawnFailureReport>
    );
  }

  return (
    <HostSpawnFailureReport failures={spawnFailures} onDismiss={dismissSpawnFailures}>
      {renderShell({
        onSpawnFailure, startupTarget, initialSaveSourceRef, onSelectHost: returnToStartup,
        dayEndPersistenceRef, sessionSetup, setSessionSetup,
        preSimulationDays: preview?.setup === sessionSetup ? preview.days : 0,
        returningToStartup, returningToStartupRef, startupReturnError,
        autoOrderMgrRef, hostRef, notice, setNotice,
      })}
    </HostSpawnFailureReport>
  );
}
