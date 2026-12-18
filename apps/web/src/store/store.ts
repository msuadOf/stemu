import { installHostBaseline } from "./host-baseline.ts";
/**
 * RTK store + slice 装配：snapshot / settings / trades / priceHistory / selectedStock。
 *
 * 协议流：host 交付 generation-tagged baseline 或 EngineUpdate；协调器验证后以完整
 * timeseries frame 刷新行情/时钟，效果流独立追加有限成交带。
 *
 * 各 slice 拆到独立文件，这里只做装配与统一导出。
 */
import { configureStore, createSlice, type PayloadAction } from "@reduxjs/toolkit";
import type { Cents } from "../types/engine";
import type { DailyCandle } from "../types/generated/DailyCandle.ts";
import type { MarketSnap } from "../types/generated/MarketSnap.ts";
import type { CodedRuntimeDelta, CodedSnapshot, CodedTradeEvent } from "../host/protocol/stock-identity.ts";
import { priceHistoryReducer } from "./priceHistorySlice.ts";
import { selectedStockReducer } from "./selectedStockSlice.ts";
import { remoteMembershipReducer } from "./remote-membership.ts";
// B3 远程登录：成员选择器/action 经 store 根重导出（18725d07 契约——
// 消费方自 ./store.ts import）。
export { setRemoteMembership, selectCanControl, selectPlayerAccount, selectPlayerAccountId } from "./remote-membership.ts";
import { companyReducer } from "./company-slice.ts";
import { chartSettingsReducer } from "./chart-settings-slice.ts";
import type { PlayerWorkingOrder } from "../host/player-working-orders.ts";

import { applyRuntimeDelta, retainUnchangedEntries } from "../host/protocol/runtime-delta.ts";
import { ProtocolError } from "../host/protocol/types.ts";

// ── snapshotSlice ──

interface SnapshotState {
  snapshot: CodedSnapshot | null;
  lastSeq: number;
  generation: string | null;
  playerWorkingOrders: Record<number, PlayerWorkingOrder>;
  playerOrdersReady: boolean;
}

const initialSnapshotState: SnapshotState = {
  snapshot: null,
  lastSeq: 0,
  generation: null,
  playerWorkingOrders: {},
  playerOrdersReady: false,
};

const snapshotSlice = createSlice({
  name: "snapshot",
  initialState: initialSnapshotState,
  reducers: {
    setSnapshot(state, action: PayloadAction<CodedSnapshot>) {
      state.snapshot = action.payload;
      state.lastSeq = action.payload.seq;
    },
    installProtocolSnapshotBaseline(state, action: PayloadAction<{ readonly snapshot: CodedSnapshot; readonly generation: string; readonly playerWorkingOrders?: Record<number, PlayerWorkingOrder> }>) {
      state.snapshot = action.payload.snapshot;
      state.lastSeq = action.payload.snapshot.seq;
      state.generation = action.payload.generation;
      state.playerWorkingOrders = action.payload.playerWorkingOrders ?? {};
      state.playerOrdersReady = action.payload.playerWorkingOrders !== undefined;
    },
    installProtocolWorkingOrdersBaseline(state, action: PayloadAction<{
      readonly generation: string; readonly tick: number; readonly seq: number;
      readonly orders: Record<number, PlayerWorkingOrder>;
    }>) {
      if (state.snapshot === null || state.generation !== action.payload.generation
        || state.lastSeq !== action.payload.seq || state.snapshot.tick !== action.payload.tick
        || state.playerOrdersReady) {
        throw new ProtocolError("PROTOCOL_CURSOR", "store.snapshot.working_orders_baseline", "委托基线与当前 generation、tick 或 seq 不匹配");
      }
      state.playerWorkingOrders = action.payload.orders;
      state.playerOrdersReady = true;
    },
    applyProtocolRuntimeDelta(state, action: PayloadAction<{
      readonly generation: string;
      readonly delta: CodedRuntimeDelta;
      readonly markets: CodedSnapshot["markets"];
      readonly activeDailyCandles: CodedSnapshot["active_daily_candles"];
      readonly continuousPoints?: Readonly<Record<string, { readonly iopv?: string; readonly etf_issued_shares?: number }>>;
    }>) {
      const snap = state.snapshot;
      const { delta, generation, markets, activeDailyCandles, continuousPoints } = action.payload;
      if (snap === null || generation !== state.generation || delta.seq_from !== state.lastSeq || snap.seq !== state.lastSeq) {
        throw new ProtocolError("PROTOCOL_CURSOR", "store.snapshot.runtime_delta", "增量与当前基线 generation 或 seq 游标不匹配");
      }
      const projection = applyRuntimeDelta({ snapshot: snap, playerWorkingOrders: state.playerWorkingOrders, playerOrdersReady: state.playerOrdersReady }, delta, markets, activeDailyCandles);
      const etfMarket = projection.snapshot.etf_market;
      const etfPoint = etfMarket !== undefined ? continuousPoints?.[etfMarket.code] : undefined;
      const liveIopv = etfPoint?.iopv;
      const liveIssuedShares = etfPoint?.etf_issued_shares;
      if (etfMarket !== undefined && (liveIopv !== undefined || liveIssuedShares !== undefined)) {
        const nextIopv = liveIopv ?? etfMarket.iopv;
        const iopvCents = Number(nextIopv);
        const priceCents = Number(projection.snapshot.markets[etfMarket.code]?.last_price);
        const premiumBp = iopvCents > 0 && priceCents > 0
          ? Math.round(((priceCents - iopvCents) * 10_000) / iopvCents)
          : etfMarket.premium_bp;
        state.snapshot = {
          ...projection.snapshot,
          etf_market: {
            ...etfMarket,
            iopv: nextIopv,
            premium_bp: premiumBp,
            ...(liveIssuedShares !== undefined ? { issued_shares: liveIssuedShares } : {}),
          },
        };
      } else {
        state.snapshot = projection.snapshot;
      }
      state.playerWorkingOrders = projection.playerWorkingOrders;
      state.playerOrdersReady = projection.playerOrdersReady;
      state.lastSeq = delta.seq_to;
    },
    applyProtocolFrame(state, action: PayloadAction<{
      readonly tick: number;
      readonly seq: number;
      readonly markets: Record<string, MarketSnap>;
      readonly activeDailyCandles: Record<string, DailyCandle>;
    }>) {
      const snap = state.snapshot;
      if (snap === null || action.payload.seq < state.lastSeq) return;
      snap.tick = action.payload.tick;
      snap.seq = action.payload.seq;
      snap.markets = retainUnchangedEntries(snap.markets, action.payload.markets);
      snap.active_daily_candles = retainUnchangedEntries(snap.active_daily_candles, action.payload.activeDailyCandles);
      state.lastSeq = action.payload.seq;
    },
  },
  extraReducers(builder) {
    builder.addCase(installHostBaseline, (state, { payload }) => {
      state.snapshot = payload.snapshot; state.lastSeq = payload.snapshot.seq;
      state.generation = payload.generation;
      state.playerWorkingOrders = payload.playerWorkingOrders ?? {};
      state.playerOrdersReady = payload.playerWorkingOrders !== undefined;
    });
  },
});

// ── tradesSlice ──

interface TradesState {
  items: CodedTradeEvent[];
}

const MAX_TRADES = 100;

const initialTradesState: TradesState = {
  items: [],
};

const tradesSlice = createSlice({
  name: "trades",
  initialState: initialTradesState,
  reducers: {
    appendTrades(state, action: PayloadAction<CodedTradeEvent[]>) {
      const incoming = action.payload;
      if (incoming.length === 0) return;
      const merged = [...[...incoming].reverse(), ...state.items];
      state.items = merged.length > MAX_TRADES ? merged.slice(0, MAX_TRADES) : merged;
    },
    clearTrades(state) {
      state.items = [];
    },
  },
});

// ── settingsSlice ──

type Theme = "light" | "dark";
export type IndicatorDataSource = "frontend" | "rust";

interface SettingsState {
  speed: number;
  running: boolean;
  theme: Theme;
  pauseAfterClose: boolean;
  pauseBeforeOpen: boolean;
  indicatorDataSource: IndicatorDataSource;
  /** 状态栏是否显示行情图实际绘制帧率（本机显示偏好，不影响游戏）。 */
  showRenderFps: boolean;
}

const initialSettingsState: SettingsState = {
  speed: 1,
  running: false,
  theme: "light",
  pauseAfterClose: false,
  pauseBeforeOpen: false,
  indicatorDataSource: "frontend",
  showRenderFps: true,
};

const settingsSlice = createSlice({
  name: "settings",
  initialState: initialSettingsState,
  reducers: {
    setSpeed(state, action: PayloadAction<number>) {
      state.speed = action.payload;
    },
    setRunning(state, action: PayloadAction<boolean>) {
      state.running = action.payload;
    },
    setTheme(state, action: PayloadAction<Theme>) {
      state.theme = action.payload;
    },
    setPauseAfterClose(state, action: PayloadAction<boolean>) {
      state.pauseAfterClose = action.payload;
    },
    setPauseBeforeOpen(state, action: PayloadAction<boolean>) {
      state.pauseBeforeOpen = action.payload;
    },
    setIndicatorDataSource(state, action: PayloadAction<IndicatorDataSource>) {
      state.indicatorDataSource = action.payload;
    },
    setShowRenderFps(state, action: PayloadAction<boolean>) {
      state.showRenderFps = action.payload;
    },
  },
});

export const { setSnapshot, applyProtocolFrame, installProtocolSnapshotBaseline, installProtocolWorkingOrdersBaseline, applyProtocolRuntimeDelta } = snapshotSlice.actions;
export const snapshotReducer = snapshotSlice.reducer;
export const { appendTrades, clearTrades } = tradesSlice.actions;
export const { setSpeed, setRunning, setTheme, setPauseAfterClose, setPauseBeforeOpen, setIndicatorDataSource, setShowRenderFps } = settingsSlice.actions;

// ── autoOrdersSlice ──

export interface AutoOrderUI {
  id: string;
  code: string;
  type: "stopProfit" | "stopLoss" | "buyTrigger" | "sellTrigger";
  triggerPrice: Cents;
  qty: number;
  side: "Buy" | "Sell";
  enabled: boolean;
  triggered: boolean;
}

interface AutoOrdersState {
  items: AutoOrderUI[];
}

const initialAutoOrdersState: AutoOrdersState = {
  items: [],
};

const autoOrdersSlice = createSlice({
  name: "autoOrders",
  initialState: initialAutoOrdersState,
  reducers: {
    addAutoOrder(state, action: PayloadAction<AutoOrderUI>) {
      state.items.push(action.payload);
    },
    removeAutoOrder(state, action: PayloadAction<string>) {
      state.items = state.items.filter((o) => o.id !== action.payload);
    },
    toggleAutoOrder(state, action: PayloadAction<string>) {
      const o = state.items.find((x) => x.id === action.payload);
      if (o) o.enabled = !o.enabled;
    },
    markTriggered(state, action: PayloadAction<string>) {
      const o = state.items.find((x) => x.id === action.payload);
      if (o) o.triggered = true;
    },
    clearTriggeredOrders(state) {
      state.items = state.items.filter((o) => !o.triggered);
    },
    clearAutoOrders(state) {
      state.items = [];
    },
  },
});

export const {
  addAutoOrder,
  removeAutoOrder,
  toggleAutoOrder,
  markTriggered,
  clearTriggeredOrders,
  clearAutoOrders,
} = autoOrdersSlice.actions;

export const store = configureStore({
  reducer: {
    snapshot: snapshotReducer,
    trades: tradesSlice.reducer,
    settings: settingsSlice.reducer,
    priceHistory: priceHistoryReducer,
    selectedStock: selectedStockReducer,
    remoteMembership: remoteMembershipReducer,
    autoOrders: autoOrdersSlice.reducer,
    company: companyReducer,
    chartSettings: chartSettingsReducer,
  },
});

export type RootState = ReturnType<typeof store.getState>;
export type AppDispatch = typeof store.dispatch;
