import { Button } from "@blueprintjs/core";
import { yuan } from "../utils/format.ts";
import type { PlayerWorkingOrder } from "./player-orders.ts";

interface Props {
  playerOrders: readonly PlayerWorkingOrder[];
  cancelingOrderIds: ReadonlySet<number>;
  cancelAllPending: boolean;
  cancelAllOrders(): Promise<void>;
  cancelPlayerOrder(order: PlayerWorkingOrder): Promise<void>;
}

export function PlayerOrdersPanel({
  playerOrders,
  cancelingOrderIds,
  cancelAllPending,
  cancelAllOrders,
  cancelPlayerOrder,
}: Props) {
  return (
    <section className="player-orders" aria-labelledby="player-orders-title">
      <h4 id="player-orders-title" className="auto-title">
        当前活动委托{" "}
        <Button
          small
          disabled={cancelAllPending}
          loading={cancelAllPending}
          onClick={() => void cancelAllOrders()}
        >
          取消所有
        </Button>
      </h4>
      <p className="trade-timing-note">
        撤销点击时列表中的全部挂单，未受理委托需另行核对；自动保持开启。撤单结果以引擎受理为准。
      </p>
      {playerOrders.length === 0 ? (
        <p className="player-orders-empty">暂无活动委托；限价单未成交时会显示在这里。</p>
      ) : (
        <ul className="player-order-list">
          {playerOrders.map((order) => (
            <li key={`${order.code}-${order.id}`} className="player-order-item" data-order-venue={order.venue}>
              <span className="player-order-id">#{order.id}</span>
              <span className={order.side === "Buy" ? "up" : "down"}>{order.side === "Buy" ? "买" : "卖"}</span>
              <span className="mono">{order.code}</span>
              <span className="num">
                {yuan(order.price)} 元 · {order.remainingQty} 股
              </span>
              <span className="player-order-freeze">{order.frozen === "Cash" ? "资金已冻结" : "股份已冻结"}</span>
              <Button
                small
                minimal
                intent="warning"
                loading={cancelingOrderIds.has(order.id)}
                disabled={cancelingOrderIds.has(order.id)}
                onClick={() => void cancelPlayerOrder(order)}
              >
                撤单
              </Button>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
