import { rejectionText } from "../../utils/format.ts";
import type { ContinuousPoint } from "../../types/generated/ContinuousPoint.ts";
import { ProtocolError, type AutomaticOrderPoint, type ProtocolEffect } from "./types.ts";
import { codedFactIdentity, type CodedEvent, type CodedEventFact } from "./stock-identity.ts";

function assertNever(value: never): never {
  throw new ProtocolError("PROTOCOL_MALFORMED", "protocol.effects", `未处理拒单原因：${String(value)}`);
}

function effectsFromEvent(event: CodedEvent, tick: number): readonly ProtocolEffect[] {
  if ("IntentRejected" in event) {
    const reason = rejectionText(event.IntentRejected.reason, assertNever);
    // account 0 是现有玩家账户；NPC 业务拒单保留为事实，不冒充玩家操作反馈。
    if (event.IntentRejected.account !== "0") return [];
    return [{ kind: "notice", message: `委托被拒：${event.IntentRejected.code} - ${reason}` }];
  }
  if ("SettlementError" in event) {
    return [{ kind: "notice", message: `结算错误：${event.SettlementError.code} - ${event.SettlementError.reason}` }];
  }
  if ("Trade" in event) return [{ kind: "trade", event: { ...event.Trade, tick } }];
  return [];
}

function sortedPoints(points: Readonly<Record<string, ContinuousPoint>>): readonly AutomaticOrderPoint[] {
  return Object.entries(points)
    .sort(([left], [right]) => left.localeCompare(right))
    .map(([code, point]) => ({ code, ...point }));
}

export function effectsFromFacts(
  facts: readonly CodedEventFact[],
  continuousPoints: Readonly<Record<string, ContinuousPoint>>,
  tick: number,
): readonly ProtocolEffect[] {
  const effects = facts
    .slice()
    .sort((left, right) => codedFactIdentity(left).localeCompare(codedFactIdentity(right)))
    .flatMap((fact) => effectsFromEvent(fact.event, tick));
  const points = sortedPoints(continuousPoints);
  if (points.length > 0) effects.push({ kind: "automatic-order", points });
  return effects;
}

export function civilBarrierEffects(kinds: readonly string[]): readonly ProtocolEffect[] {
  const effects: ProtocolEffect[] = [];
  if (kinds.includes("AfterClose")) {
    effects.push({ kind: "civil-barrier", barrier: "AfterClose", message: "收盘后刷新已完成" });
  }
  if (kinds.includes("BeforeOpen")) {
    effects.push({ kind: "civil-barrier", barrier: "BeforeOpen", message: "开盘前资讯刷新已完成" });
  }
  return effects;
}
