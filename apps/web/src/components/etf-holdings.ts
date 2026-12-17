export interface PcfHoldingEntry {
  readonly code: string;
  readonly shares_per_basket: number;
}

export interface PrevCloseMarketQuote {
  readonly last_close: string;
}

/**
 * 按上个交易日收盘价（`last_close`）与 PCF 每篮子成份股股数计算各成份股持仓市值占比（百分比，保留 3 位小数精度）。
 *
 * 说明：A 股 ETF 申购赎回清单（PCF）按上一交易日收盘口径披露持仓结构，日内不随盘中瞬时成交价抖动；
 * 缺失 PCF 或缺少任一成份股上日收盘价时返回空 Map，绝不静默回退到开局初始权重。
 */
export function computeEtfPrevCloseHoldingWeightPct(
  pcf: readonly PcfHoldingEntry[] | undefined,
  markets: Readonly<Record<string, PrevCloseMarketQuote | undefined>> | undefined,
): Map<string, number> {
  const result = new Map<string, number>();
  if (pcf === undefined || pcf.length === 0 || markets === undefined) {
    return result;
  }
  const values: Array<{ code: string; valueCents: bigint }> = [];
  let totalValueCents = 0n;
  for (const item of pcf) {
    const quote = markets[item.code];
    if (quote === undefined) {
      return new Map();
    }
    const prevCloseCents = BigInt(quote.last_close);
    if (prevCloseCents <= 0n || item.shares_per_basket < 0) {
      return new Map();
    }
    const valueCents = BigInt(item.shares_per_basket) * prevCloseCents;
    values.push({ code: item.code, valueCents });
    totalValueCents += valueCents;
  }
  if (totalValueCents <= 0n) {
    return result;
  }
  for (const entry of values) {
    const bp = Number((entry.valueCents * 100_000n + totalValueCents / 2n) / totalValueCents);
    result.set(entry.code, bp / 1000);
  }
  return result;
}
