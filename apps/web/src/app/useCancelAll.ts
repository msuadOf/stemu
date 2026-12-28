import { useRef, useState, type RefObject } from "react";
import type { QuickTrading } from "./quick-trading.ts";
import type { PlayerWorkingOrder } from "../components/player-orders.ts";

/** 只撤点击时已知的活动委托。受理事件没有请求标识，不能把此后收到的玩家新单当成旧单。 */
export function useCancelAll(
  trading: QuickTrading,
  orders: readonly PlayerWorkingOrder[],
  generation: RefObject<number>,
  notice: (message: string) => void,
) {
  const [pending, setPending] = useState<number | null>(null);
  const running = useRef<number | null>(null);
  async function cancelAllOrders() {
    if (running.current === generation.current) return;
    const session = generation.current;
    const inFlight = trading.pendingReservations().count > 0;
    running.current = session;
    setPending(session);
    try {
      await trading.cancelAll(orders);
      if (session !== generation.current) return;
      const result = orders.length ? `已提交全部 ${orders.length} 笔挂单的撤单请求` : "暂无活动挂单";
      notice(result + "；自动保持开启" + (inFlight ? "；在途委托尚未确认，请在受理后核对" : ""));
    } catch (error) {
      if (session === generation.current)
        notice(`取消所有失败：${error instanceof Error ? error.message : String(error)}`);
    } finally {
      if (running.current === session) {
        running.current = null;
        setPending(null);
      }
    }
  }
  return { cancelAllOrders, cancelAllPending: pending === generation.current };
}
