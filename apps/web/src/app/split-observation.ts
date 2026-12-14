import type { CodedEventFact } from "../host/protocol/stock-identity.ts";
import type { PlayerWorkingOrder } from "../host/player-working-orders.ts";
import type { SplitObservation } from "./quick-trading.ts";
import type { SplitOutcomeFact } from "./split-order.ts";

const PLAYER_ACCOUNT = "0";

/** 从本批协议事实中提取本人委托回执（受理 / 成交 / 撤单 / 拒绝），供拆单任务解除“等待回执”。 */
export function playerOutcomeFacts(facts: readonly CodedEventFact[]): SplitOutcomeFact[] {
  const outcomes: SplitOutcomeFact[] = [];
  for (const { event } of facts) {
    if ("OrderAccepted" in event && event.OrderAccepted.account === PLAYER_ACCOUNT) outcomes.push({ kind: "accepted", code: event.OrderAccepted.code, side: event.OrderAccepted.side });
    else if ("IntentRejected" in event && event.IntentRejected.account === PLAYER_ACCOUNT) outcomes.push({ kind: "rejected", code: event.IntentRejected.code });
    else if ("OrderCanceled" in event && event.OrderCanceled.account === PLAYER_ACCOUNT) outcomes.push({ kind: "canceled", code: event.OrderCanceled.code });
    else if ("Trade" in event && event.Trade.taker === PLAYER_ACCOUNT) outcomes.push({ kind: "traded", code: event.Trade.code });
  }
  return outcomes;
}

/** 由一次已应用的协议归约构造拆单观察：本批事实 + 与快照同步的本人活动挂单。 */
export function splitObservation(input: {
  readonly frames: readonly { readonly facts: readonly CodedEventFact[] }[];
  readonly playerWorkingOrders: Readonly<Record<number, PlayerWorkingOrder>>;
  readonly playerOrdersReady: boolean;
}): SplitObservation {
  return {
    facts: input.frames.flatMap(frame => playerOutcomeFacts(frame.facts)),
    workingOrders: input.playerOrdersReady ? Object.values(input.playerWorkingOrders).map(order => ({ code: order.code, side: order.side })) : null,
  };
}
