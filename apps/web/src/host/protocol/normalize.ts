import type { CatalogResolver } from "../catalog-resolver.ts";
import { parseEngineUpdate, parseProtocolIntradayFramesRaw } from "./parse.ts";
import { ProtocolError, type NormalizedEngineUpdate, type NormalizedTickFrame } from "./types.ts";
import { codedFactIdentity, type CodedEngineUpdate, type CodedTickFrame, translateEngineUpdate, translateTickFrames } from "./stock-identity.ts";
import { validateEngineUpdate } from "./validate.ts";

// 每条事实只生成一次排序键，避免在比较器中反复序列化。
function sortedFacts(facts: CodedTickFrame["facts"]) {
  if (facts.length < 2) return [...facts];
  return facts.map(fact => ({ fact, key: codedFactIdentity(fact) }))
    .sort((left, right) => left.key.localeCompare(right.key))
    .map(item => item.fact);
}

export function normalizeFrame(frame: CodedTickFrame): NormalizedTickFrame {
  return {
    tick: frame.tick,
    events: frame.facts.map((fact) => fact.event).sort((left, right) => eventSeq(left) - eventSeq(right)),
    facts: sortedFacts(frame.facts),
    continuousPoints: frame.timeseries_payload.continuous_points,
    auctionPoints: frame.timeseries_payload.auction_points,
    closedDailyCandles: frame.timeseries_payload.closed_daily_candles,
    activeDailyCandles: frame.timeseries_payload.active_daily_candles,
    markets: frame.timeseries_payload.markets,
    seqFrom: frame.seq_from,
    seqTo: frame.seq_to,
  };
}

function eventSeq(event: CodedTickFrame["events"][number]): number {
  if ("Trade" in event) return event.Trade.seq;
  if ("AuctionTick" in event) return event.AuctionTick.seq;
  if ("AuctionCompleted" in event) return event.AuctionCompleted.seq;
  if ("PriceTick" in event) return event.PriceTick.seq;
  if ("DayBoundary" in event) return event.DayBoundary.seq;
  if ("CivilDateAdvanced" in event) return event.CivilDateAdvanced.seq;
  if ("CompanyDisclosurePublished" in event) return event.CompanyDisclosurePublished.seq;
  if ("IntentRejected" in event) return event.IntentRejected.seq;
  if ("SettlementError" in event) return event.SettlementError.seq;
  if ("OrderCanceled" in event) return event.OrderCanceled.seq;
  if ("OrderAccepted" in event) return event.OrderAccepted.seq;
  throw new ProtocolError("PROTOCOL_MALFORMED", "protocol.normalize", `未处理事件变体：${String(event)}`);
}

export function parseNormalizedBaselineIntraday(value: unknown, path: string, identity: CatalogResolver): readonly NormalizedTickFrame[] {
  const raw = parseProtocolIntradayFramesRaw(value, path);
  return translateTickFrames(raw, path, identity).map(normalizeFrame);
}

export function normalizeEngineUpdate(update: CodedEngineUpdate): NormalizedEngineUpdate {
  if ("TickBatch" in update) {
    return {
      kind: "tick-batch",
      frames: update.TickBatch.frames.map(normalizeFrame),
      runtimeSnapshot: update.TickBatch.runtime_snapshot,
      runtimeDelta: update.TickBatch.runtime_delta === undefined ? null : update.TickBatch.runtime_delta,
    };
  }
  return {
    kind: "civil-update",
    update: {
      ...update.CivilUpdate,
      events: update.CivilUpdate.facts.map((fact) => fact.event).sort((left, right) => eventSeq(left) - eventSeq(right)),
      facts: sortedFacts(update.CivilUpdate.facts),
    },
    refresh: update.CivilUpdate.refresh,
    intraday: update.CivilUpdate.refresh.intraday.map(normalizeFrame),
  };
}

export function parseNormalizedEngineUpdate(value: unknown, identity: CatalogResolver): NormalizedEngineUpdate {
  const update = parseEngineUpdate(value);
  // 事实先以数值形态通过稳定键与 seq 覆盖校验，再整体翻译为代码串。
  validateEngineUpdate(update, identity);
  return normalizeEngineUpdate(translateEngineUpdate(update, "EngineUpdate", identity));
}
