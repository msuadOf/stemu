import type { CredentialStore } from "../auth/credential-store.ts";
import { createNewSessionSeed } from "../config/session-seed.ts";
import { RemoteLoginScreen } from "./RemoteLoginScreen.tsx";
import { useCallback, useMemo, useRef, useState, type Dispatch, type MutableRefObject, type ReactElement, type SetStateAction } from "react";
import { DEFAULT_SETUP } from "../config/defaults";
import { companyDraftOf, type CompanyNewGameDraft } from "../config/company-default-preset.ts";
import { parseStartDate, setupWithStartDate } from "../components/start-date.ts";
import type { ReportFrequencyDraft } from "../components/report-frequency.ts";
import { tradingFeesDraftOf, type TradingFeesDraft } from "../components/trading-fees.ts";
import {
  etfStabilizationDraftOf,
  type EtfStabilizationDraft,
} from "../components/etf-stabilization-draft.ts";
import { DEFAULT_STARTUP_NEW_GAME_FEATURES } from "../host/new-game-features.ts";
import type { AutoOrderManager } from "../components/auto-order-manager.ts";
import type { EngineHost } from "../host/engine-host.ts";
import type { HostFailure } from "../host/host-update.ts";
import { initialStartupTarget, type StartupMode, type StartupTarget } from "../host/startup-policy.ts";
import { DayEndPersistence } from "../save/day-end-persistence.ts";
import { InitialSaveSource } from "../save/session-replacement.ts";
import type { InitialArchive } from "../save/quick-start.ts";
import { clearAutoOrders, setRunning, store } from "../store/store.ts";
import type { FloatAllocation, SessionSetup } from "../types/engine.ts";
import { HostSpawnFailureReport } from "./HostStatusViews.tsx";
import { TRADING_E2E_MODE } from "../host/runtime-mode.ts";
import { applyNewGameDrafts, reportFrequencyDraftOf } from "./new-game-setup.ts";
import { NewGameSetupFields } from "./NewGameSetupFields.tsx";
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
  const [startDateDraft, setStartDateDraft] = useState<string>(INITIAL_SESSION_SETUP.start_date);
  const [startDateError, setStartDateError] = useState<string | null>(null);
  const [floatAllocationDraft, setFloatAllocationDraft] = useState<FloatAllocation>(INITIAL_SESSION_SETUP.float_allocation);
  const [tradingFeesDraft, setTradingFeesDraft] = useState<TradingFeesDraft>(() => tradingFeesDraftOf(INITIAL_SESSION_SETUP));
  const [reportFrequencyDraft, setReportFrequencyDraft] = useState<ReportFrequencyDraft>(() => reportFrequencyDraftOf(INITIAL_SESSION_SETUP));
  const [companyDraft, setCompanyDraft] = useState<CompanyNewGameDraft>(() => companyDraftOf(INITIAL_SESSION_SETUP));
  const [etfStabilizationDraft, setEtfStabilizationDraft] = useState<EtfStabilizationDraft>(() => etfStabilizationDraftOf(INITIAL_SESSION_SETUP));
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
      setStartupTarget(null);
    } catch (failure) {
      setStartupReturnError(`返回启动选择失败：${failure instanceof Error ? failure.message : String(failure)}；尚未开始下一局，请反馈此错误或重新打开应用。`);
    } finally {
      returningToStartupRef.current = false;
      setReturningToStartup(false);
    }
  }, []);
  const newGameSettingsNode = <NewGameSetupFields
    startDate={startDateDraft}
    startDateError={startDateError}
    onStartDateChange={(value) => { setStartDateDraft(value); setStartDateError(null); setStartupError(null); }}
    floatAllocation={floatAllocationDraft}
    onFloatAllocationChange={(value) => { setFloatAllocationDraft(value); setStartupError(null); }}
    tradingFees={tradingFeesDraft}
    onTradingFeesChange={(value) => { setTradingFeesDraft(value); setStartupError(null); }}
    reportFrequency={reportFrequencyDraft}
    onReportFrequencyChange={(value) => { setReportFrequencyDraft(value); setStartupError(null); }}
    company={companyDraft}
    onCompanyChange={(value) => { setCompanyDraft(value); setStartupError(null); }}
    etfStabilization={etfStabilizationDraft}
    onEtfStabilizationChange={(value) => { setEtfStabilizationDraft(value); setStartupError(null); }}
    features={DEFAULT_STARTUP_NEW_GAME_FEATURES}
  />;
  const remoteSetupState = useMemo(() => {
    const parsedDate = parseStartDate(startDateDraft);
    if (parsedDate.kind !== "valid") return { setup: sessionSetup, error: parsedDate.message };
    try {
      return {
        setup: applyNewGameDrafts(setupWithStartDate(INITIAL_SESSION_SETUP, parsedDate.value), {
          floatAllocation: floatAllocationDraft,
          tradingFees: tradingFeesDraft,
          reportFrequency: reportFrequencyDraft,
          company: companyDraft,
          etfStabilization: etfStabilizationDraft,
          features: DEFAULT_STARTUP_NEW_GAME_FEATURES,
        }),
        error: null as string | null,
      };
    } catch (draftError) {
      return {
        setup: sessionSetup,
        error: draftError instanceof Error ? draftError.message : String(draftError),
      };
    }
  }, [startDateDraft, floatAllocationDraft, tradingFeesDraft, reportFrequencyDraft, companyDraft, etfStabilizationDraft, sessionSetup]);
  const remoteCreationSettings = <>
    {newGameSettingsNode}
    {remoteSetupState.error !== null && <p role="alert">新游戏设置不完整：{remoteSetupState.error}</p>}
  </>;
  if (startupTarget === null) {
    return <HostSpawnFailureReport failures={spawnFailures} onDismiss={dismissSpawnFailures}><StartupScreen archive={startup.archive} mode={startupMode} remoteAddress={remoteAddress} error={startupError}
      developmentHint={import.meta.env.DEV && (import.meta.env.VITE_ENGINE_HOST !== undefined || import.meta.env.VITE_REMOTE_BASE_URL !== undefined)}
      newGameSettings={newGameSettingsNode}
      onModeChange={(mode) => { setStartupMode(mode); setStartupError(null); }}
      onAddressChange={(address) => { setRemoteAddress(address); setStartupError(null); }}
      onStart={(choice) => {
        try {
          const target = startup.selectTarget(startupMode, remoteAddress);
          setStartupError(null);
          setStartDateError(null);
          if (target.kind === "remote") setRemoteSeed(createNewSessionSeed().toString());
          if (target.kind !== "remote") {
            initialSaveSourceRef.current = new InitialSaveSource<InitialArchive>();
            if (choice === "new") {
              const parsedDate = parseStartDate(startDateDraft);
              if (parsedDate.kind !== "valid") {
                setStartDateError(parsedDate.message);
                setStartupError(parsedDate.message);
                return;
              }
              const nextSetup = applyNewGameDrafts(setupWithStartDate(INITIAL_SESSION_SETUP, parsedDate.value), {
                floatAllocation: floatAllocationDraft,
                tradingFees: tradingFeesDraft,
                reportFrequency: reportFrequencyDraft,
                company: companyDraft,
                etfStabilization: etfStabilizationDraft,
                features: DEFAULT_STARTUP_NEW_GAME_FEATURES,
              });
              initialSaveSourceRef.current.reset();
              setSessionSetup(nextSetup);
            }
          }
          setStartupTarget(target);
        } catch (startupFailure) {
          setStartupError(startupFailure instanceof Error ? startupFailure.message : String(startupFailure));
        }
      }} /></HostSpawnFailureReport>;
  }
  if (startupTarget.kind === "remote" && startupTarget.market === undefined) {
    if (remoteSeed === null) throw new Error("远程市场创建选项缺少种子");
    return <HostSpawnFailureReport failures={spawnFailures} onDismiss={dismissSpawnFailures}>
      <RemoteLoginScreen createCredentialStore={createCredentialStore} baseUrl={startupTarget.baseUrl} setup={remoteSetupState.setup} seed={remoteSeed}
        creationSettings={remoteCreationSettings}
        onConnected={(token, context, created) => setStartupTarget({ ...startupTarget, market: { token, context, created } })}
        onBack={() => setStartupTarget(null)} />
    </HostSpawnFailureReport>;
  }
  return (
    <HostSpawnFailureReport failures={spawnFailures} onDismiss={dismissSpawnFailures}>
      {renderShell({
        onSpawnFailure, startupTarget, initialSaveSourceRef, onSelectHost: returnToStartup,
        dayEndPersistenceRef, sessionSetup, setSessionSetup,
        returningToStartup, returningToStartupRef, startupReturnError,
        autoOrderMgrRef, hostRef, notice, setNotice,
      })}
    </HostSpawnFailureReport>
  );
}
