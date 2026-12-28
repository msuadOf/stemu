import type { StrictSaveEnvelope } from "../save/schema/root.ts"
import type { CodedEvent as Event } from "../host/protocol/stock-identity.ts"
import type { PlayerWorkingOrder } from "../host/player-working-orders.ts"
export type { PlayerWorkingOrder } from "../host/player-working-orders.ts"

type WorkingOrderSource = Pick<StrictSaveEnvelope, "resting_orders">

export function projectPlayerOrders(slot: WorkingOrderSource, venue: PlayerWorkingOrder["venue"]): readonly PlayerWorkingOrder[] {
  const orders: PlayerWorkingOrder[] = []
  // 统一 book 后存档不再携带独立竞价委托集合；投影 resting_orders 的调用方
  // 必须显式交出权威 venue，不从另一份委托集合或默认值猜测。
  for (const [code, restingOrders] of Object.entries(slot.resting_orders)) {
    for (const order of restingOrders) {
      if (order.owner !== "0" || order.qty === 0) continue
      orders.push({
        id: order.id,
        code,
        side: order.side,
        price: order.price,
        remainingQty: order.qty,
        venue,
        frozen: order.side === "Buy" ? "Cash" : "Shares",
      })
    }
  }
  return orders.sort((left, right) => left.id - right.id)
}

type PlayerOrderFact = { readonly event: Event }

export class PlayerOrderRefreshGate {
  private generation = 0

  next(): number {
    return ++this.generation
  }

  invalidate(): void {
    this.generation += 1
  }

  isCurrent(generation: number): boolean {
    return generation === this.generation
  }
}

/** 拒单没有委托 id，仅撤单类拒绝需要核对同证券的等待状态。 */
export function playerOrderChanges(frames: readonly { facts: readonly PlayerOrderFact[] }[]) {
  let refresh = false;
  const rejectedCodes = new Set<string>();
  for (const { facts } of frames) {
    for (const { event } of facts) {
      if ("IntentRejected" in event && event.IntentRejected.account === "0") {
        const { reason, code } = event.IntentRejected;
        if (reason === "AuctionOrderNotCancelable" || reason === "OrderNotFound"
          || reason === "OrderAlreadyFilled" || reason === "NotOrderOwner") {
          rejectedCodes.add(code);
          refresh = true;
        }
      } else if (("OrderAccepted" in event && event.OrderAccepted.account === "0")
        || ("OrderCanceled" in event && event.OrderCanceled.account === "0")
        || ("Trade" in event && (event.Trade.maker === "0" || event.Trade.taker === "0"))
        || "AuctionCompleted" in event || "DayBoundary" in event) {
        refresh = true;
      }
    }
  }
  return { refresh, rejectedCodes };
}

export function playerOrderFactsRequireRefresh(facts: readonly PlayerOrderFact[]): boolean {
  return playerOrderChanges([{ facts }]).refresh;
}
