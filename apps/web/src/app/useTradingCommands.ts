import { useCallback, useMemo, useRef, useState, type MutableRefObject } from "react";
import type { EngineHost } from "../host/engine-host.ts";
import type { AccountSnap, Cents, Intent, SessionSetup } from "../types/engine.ts";
import { tradingFieldErrors, type TradingFieldErrors } from "./trading-field-errors.ts";
import { store, addAutoOrder } from "../store/store.ts";
import { AUTO_ORDER_LABELS, type AutoOrderManager, type AutoOrderType } from "../components/auto-order-manager.ts";
import { playerOrderChanges, type PlayerOrderRefreshGate, type PlayerWorkingOrder } from "../components/player-orders.ts";
import { parseShareQuantity, parseYuanPrice, validateAShareQuantity } from "../utils/trade-input.ts";
import { buildPlayerOrderIntent, playerOrderDescription, type LimitPriceChoice } from "../utils/symbolic-limit-order.ts";

interface Options {
  hostRef: MutableRefObject<EngineHost | null>;
  playerOrderRefreshGateRef: MutableRefObject<PlayerOrderRefreshGate>;
  autoOrderMgrRef: MutableRefObject<AutoOrderManager | null>;
  activeSetup: SessionSetup;
  readPlayerAccount(): AccountSnap | null;
  protocolPlayerOrders: Readonly<Record<number, PlayerWorkingOrder>>;
  playerOrdersReady: boolean;
  setNotice(notice: string): void;
}

/** 聚合委托表单、查询列表与取消中状态；engine 与 Redux 仍为交易事实权威。 */
export function useTradingCommands({ hostRef, playerOrderRefreshGateRef, autoOrderMgrRef, activeSetup, readPlayerAccount, protocolPlayerOrders, playerOrdersReady, setNotice }: Options) {
  // 委托面板状态
  const [requestedTradeCode, setTradeCode] = useState<string>(() => activeSetup.stocks[0]?.code ?? "");
  const tradeCode = activeSetup.stocks.some((stock) => stock.code === requestedTradeCode) || activeSetup.stocks.length === 0
    ? requestedTradeCode : activeSetup.stocks[0]!.code;
  const [orderKind, setOrderKind] = useState<"limit" | "market">("limit");
  const [priceChoice, setPriceChoice] = useState<LimitPriceChoice>("fixed");
  const [priceText, updatePriceText] = useState<string>("");
  const [qtyText, updateQtyText] = useState<string>("100");
  const [touched, setTouched] = useState<ReadonlySet<string>>(new Set());
  const [submittedErrors, setSubmittedErrors] = useState<TradingFieldErrors>({});
  const fieldErrors = tradingFieldErrors(orderKind, priceChoice, priceText, qtyText);
  const visibleFieldErrors: TradingFieldErrors = { ...submittedErrors };
  if (touched.has("price") || submittedErrors.price !== undefined) visibleFieldErrors.price = fieldErrors.price;
  if (touched.has("quantity")) visibleFieldErrors.quantity = fieldErrors.quantity ?? submittedErrors.quantity;
  function setPriceText(value: string) {
    updatePriceText(value);
    setTouched((current) => new Set(current).add("price"));
    setSubmittedErrors((current) => ({ ...current, price: undefined }));
  }
  function setQtyText(value: string) {
    updateQtyText(value);
    setTouched((current) => new Set(current).add("quantity"));
    setSubmittedErrors((current) => ({ ...current, quantity: undefined }));
  }
  const [queriedPlayerOrders, setPlayerOrders] = useState<readonly PlayerWorkingOrder[]>([]);
  const playerOrders = useMemo(() => playerOrdersReady
    ? Object.values(protocolPlayerOrders).sort((left, right) => left.id - right.id)
    : queriedPlayerOrders, [playerOrdersReady, protocolPlayerOrders, queriedPlayerOrders]);
  const [cancelingOrderIds, setCancelingOrderIds] = useState<ReadonlySet<number>>(new Set());

  const cancelEpoch = useRef(0);
  const reconcileCancellations = useCallback((orders: readonly PlayerWorkingOrder[] | Readonly<Record<number, PlayerWorkingOrder>>, rejectedCodes?: ReadonlySet<string>) => {
    setCancelingOrderIds(current => {
      if (!current.size) return current;
      const remaining = new Set<number>();
      for (const order of Object.values(orders)) {
        if (current.has(order.id) && !rejectedCodes?.has(order.code)) remaining.add(order.id);
      }
      return remaining.size === current.size ? current : remaining;
    });
  }, []);

  const refreshPlayerOrders = useCallback(async (rejectedCodes?: ReadonlySet<string>) => {
    const host = hostRef.current;
    if (!host) return;
    if (store.getState().snapshot.playerOrdersReady) return;
    const generation = playerOrderRefreshGateRef.current.next();
    try {
      const orders = await host.playerWorkingOrders();
      if (playerOrderRefreshGateRef.current.isCurrent(generation) && host === hostRef.current) {
        setPlayerOrders(orders);
        reconcileCancellations(orders, rejectedCodes);
      }
    } catch (refreshError) {
      if (playerOrderRefreshGateRef.current.isCurrent(generation) && host === hostRef.current) {
        setNotice(`活动委托刷新失败：${refreshError instanceof Error ? refreshError.message : String(refreshError)}`);
      }
    }
  }, [setNotice, hostRef, playerOrderRefreshGateRef, reconcileCancellations]);

  const applyOrderFrames = useCallback((frames: Parameters<typeof playerOrderChanges>[0],
    working: Readonly<Record<number, PlayerWorkingOrder>>, ready: boolean) => {
    const changes = playerOrderChanges(frames);
    if (ready) {
      playerOrderRefreshGateRef.current.invalidate();
      reconcileCancellations(working, changes.rejectedCodes);
    } else if (changes.refresh) {
      void refreshPlayerOrders(changes.rejectedCodes);
    }
  }, [playerOrderRefreshGateRef, reconcileCancellations, refreshPlayerOrders]);

  // 自动单添加表单状态
  const [autoType, setAutoType] = useState<AutoOrderType>("stopProfit");
  const [autoTrigger, updateAutoTrigger] = useState<string>("");
  const [autoQty, updateAutoQty] = useState<string>("100");
  const [autoSubmittedErrors, setAutoSubmittedErrors] = useState<TradingFieldErrors>({});
  const autoFieldErrors = tradingFieldErrors("limit", "fixed", autoTrigger, autoQty);
  const visibleAutoErrors: TradingFieldErrors = { ...autoSubmittedErrors };
  if (touched.has("autoPrice")) visibleAutoErrors.price = autoFieldErrors.price;
  if (touched.has("autoQuantity")) visibleAutoErrors.quantity = autoFieldErrors.quantity ?? autoSubmittedErrors.quantity;
  function setAutoTrigger(value: string) {
    updateAutoTrigger(value);
    setTouched((current) => new Set(current).add("autoPrice"));
    setAutoSubmittedErrors((current) => ({ ...current, price: undefined }));
  }
  function setAutoQty(value: string) {
    updateAutoQty(value);
    setTouched((current) => new Set(current).add("autoQuantity"));
    setAutoSubmittedErrors((current) => ({ ...current, quantity: undefined }));
  }

  function buildIntent(side: "Buy" | "Sell"): Intent | null {
    const errors = tradingFieldErrors(orderKind, priceChoice, priceText, qtyText);
    if (errors.price || errors.quantity) {
      setSubmittedErrors(errors);
      setNotice(Object.values(errors).join("；"));
      return null;
    }
    let field: keyof TradingFieldErrors = "code";
    try {
      const qty = parseShareQuantity(qtyText);
      const playerAccount = readPlayerAccount();
      const position = playerAccount?.positions[tradeCode];
      const reserved = playerAccount?.reserved_sell_qty[tradeCode] ?? 0;
      const sellable = position ? Math.max(0, position.qty - position.t1_locked - reserved) : 0;
      const stock = activeSetup.stocks.find((candidate) => candidate.code === tradeCode);
      if (!stock) throw new Error(`缺少股票 ${tradeCode} 的 A 股规则配置`);
      field = "quantity";
      validateAShareQuantity(side, qty, sellable);
      setSubmittedErrors({});
      return buildPlayerOrderIntent(tradeCode, side, qty, orderKind, priceChoice, priceText);
    } catch (error) {
      setSubmittedErrors({ [field]: error instanceof Error ? error.message : String(error) });
      setNotice(error instanceof Error ? error.message : String(error));
      return null;
    }
  }

  async function submit(side: "Buy" | "Sell") {
    const intent = buildIntent(side);
    if (!intent) return;
    try {
      const currentHost = hostRef.current;
      if (!currentHost) throw new Error("游戏引擎尚未就绪");
      await currentHost.submitIntent(intent);
      const kindText = playerOrderDescription(orderKind, priceChoice, priceText);
      setNotice(`已提交${side === "Buy" ? "买入" : "卖出"}${kindText}委托：${tradeCode} ${qtyText} 股`);
    } catch (e) { setNotice(e instanceof Error ? e.message : String(e)); }
  }

  async function cancelPlayerOrder(order: PlayerWorkingOrder) {
    const host = hostRef.current;
    if (!host) {
      setNotice("游戏引擎尚未就绪，无法撤销委托");
      return;
    }
    const epoch = cancelEpoch.current;
    const stale = () => host !== hostRef.current || epoch !== cancelEpoch.current;
    setCancelingOrderIds((current) => new Set(current).add(order.id));
    try {
      await host.submitIntent({ Cancel: { code: order.code, id: order.id } });
      if (stale()) return;
      setNotice(`已提交撤单请求：委托 #${order.id}`);
    } catch (cancelError) {
      if (stale()) return;
      setCancelingOrderIds((current) => {
        const next = new Set(current);
        next.delete(order.id);
        return next;
      });
      setNotice(`撤单请求未入队：${cancelError instanceof Error ? cancelError.message : String(cancelError)}`);
    }
  }

  function addAuto() {
    const errors = tradingFieldErrors("limit", "fixed", autoTrigger, autoQty);
    if (errors.price || errors.quantity) {
      setAutoSubmittedErrors(errors);
      setNotice(Object.values(errors).join("；"));
      return;
    }
    const side: "Buy" | "Sell" = (autoType === "stopProfit" || autoType === "stopLoss" || autoType === "sellTrigger") ? "Sell" : "Buy";
    let tp: Cents;
    let qty: number;
    let field: keyof TradingFieldErrors = "code";
    try {
      tp = parseYuanPrice(autoTrigger);
      qty = parseShareQuantity(autoQty);
      const playerAccount = readPlayerAccount();
      const position = playerAccount?.positions[tradeCode];
      const reserved = playerAccount?.reserved_sell_qty[tradeCode] ?? 0;
      const sellable = position ? Math.max(0, position.qty - position.t1_locked - reserved) : 0;
      const stock = activeSetup.stocks.find((candidate) => candidate.code === tradeCode);
      if (!stock) throw new Error(`缺少股票 ${tradeCode} 的 A 股规则配置`);
      field = "quantity";
      validateAShareQuantity(side, qty, sellable);
      setAutoSubmittedErrors({});
    } catch (error) {
      setAutoSubmittedErrors({ [field]: error instanceof Error ? error.message : String(error) });
      setNotice(error instanceof Error ? error.message : String(error));
      return;
    }
    const manager = autoOrderMgrRef.current;
    if (!manager) {
      setNotice("游戏引擎尚未就绪，无法添加条件单");
      return;
    }
    const order = manager.add({ code: tradeCode, type: autoType, triggerPrice: tp, qty, side, enabled: true });
    store.dispatch(addAutoOrder(order));
    setNotice(`已添加条件单：${AUTO_ORDER_LABELS[autoType]} ${tradeCode} @ ${autoTrigger} 元`);
  }

  const clearCancelingOrderIds = useCallback(() => {
    cancelEpoch.current += 1;
    setCancelingOrderIds(new Set());
  }, []);
  const clearPlayerOrders = useCallback(() => {
    playerOrderRefreshGateRef.current.invalidate();
    setPlayerOrders([]);
    clearCancelingOrderIds();
  }, [clearCancelingOrderIds, playerOrderRefreshGateRef]);
  return {
    form: { tradeCode, orderKind, priceChoice, priceText, qtyText, autoType, autoTrigger, autoQty },
    fieldErrors: visibleFieldErrors, autoFieldErrors: visibleAutoErrors,
    setTradeCode, setOrderKind, setPriceChoice, setPriceText, setQtyText, setAutoType, setAutoTrigger, setAutoQty,
    playerOrders, cancelingOrderIds, clearPlayerOrders, clearCancelingOrderIds,
    applyOrderFrames, buildIntent, submit, cancelPlayerOrder, addAuto, refreshPlayerOrders,
  };
}
