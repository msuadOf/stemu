import { parseShareQuantity, parseYuanPrice } from "../utils/trade-input.ts";
import type { LimitPriceChoice, PlayerOrderKind } from "../utils/symbolic-limit-order.ts";

export interface TradingFieldErrors { code?: string; price?: string; quantity?: string }

export function tradingFieldErrors(orderKind: PlayerOrderKind, priceChoice: LimitPriceChoice, priceText: string, quantityText: string): TradingFieldErrors {
  const errors: TradingFieldErrors = {};
  if (orderKind === "limit" && priceChoice === "fixed") {
    try { parseYuanPrice(priceText); } catch (failure) { errors.price = failure instanceof Error ? failure.message : String(failure); }
  }
  try {
    parseShareQuantity(quantityText);
  } catch (failure) { errors.quantity = failure instanceof Error ? failure.message : String(failure); }
  return errors;
}
