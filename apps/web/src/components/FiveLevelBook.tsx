import type { CSSProperties } from "react";
import { handleBookPick, useBookTrading } from "../app/QuickTradingContext.ts";
import { buildFiveLevelBook, orderBookDepthPercent, type BookSlot } from "../market/order-book.ts";
import type { MarketSnap } from "../types/engine.ts";
import { compareMoney } from "../utils/money.ts";
import { formatSharesAsLots, yuan } from "../utils/format.ts";

function tone(diff: number) {
  return diff > 0 ? "rise" : diff < 0 ? "fall" : "flat";
}

function BookRow({
  slot,
  maximum,
  close,
  code,
}: {
  slot: BookSlot;
  maximum: number;
  close: MarketSnap["last_close"];
  code?: string;
}) {
  const trading = useBookTrading();
  const { label, level, levelIndex, tradeSide } = slot;
  function cell(field: "price" | "quantity") {
    if (!level) return "--";
    const text = field === "price" ? yuan(level[0]) : formatSharesAsLots(level[1]);
    if (!trading || !code) return text;
    return (
      <button
        type="button"
        aria-label={`${label}${field === "price" ? "价格" : "手数"} ${text}`}
        onClick={() => handleBookPick(trading, code, tradeSide, levelIndex, field)}
      >
        {text}
      </button>
    );
  }
  const depth = level ? orderBookDepthPercent(level[1], maximum) : 0;
  return (
    <div className="msd-book-row">
      <span>{label}</span>
      <b className={level ? tone(compareMoney(level[0], close)) : "flat"}>{cell("price")}</b>
      <span
        className={`msd-book-depth ${tradeSide === "Buy" ? "sell" : "buy"}`}
        style={{ "--depth": `${depth}%` } as CSSProperties}
      >
        <span>{cell("quantity")}</span>
      </span>
    </div>
  );
}

export function FiveLevelBook({ market, code }: { market: MarketSnap; code?: string }) {
  const book = buildFiveLevelBook(market.bids, market.asks);
  function rows(slots: BookSlot[]) {
    const maximum = Math.max(1, ...slots.flatMap(({ level }) => (level ? [level[1]] : [])));
    return slots.map((slot) => (
      <BookRow key={slot.label} slot={slot} maximum={maximum} close={market.last_close} code={code} />
    ));
  }
  return (
    <aside className="msd-order-book" aria-label="五档盘口，数量单位为手">
      <div className="msd-book-head">
        <b className={tone(compareMoney(market.last_price, market.last_close))}>
          大单 <small>量/手</small>
        </b>
        <span>{yuan(market.last_price)}</span>
      </div>
      {rows(book.sells)}
      <div className="msd-book-divider" />
      {rows(book.buys)}
    </aside>
  );
}
