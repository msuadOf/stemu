import type { StockSpec } from "../types/engine.ts";
import { formatDecimalCentsAsYuan, formatSharesAsLots, formatShareCount } from "../utils/format.ts";
import "./stock-metrics.css";

interface Props {
  capital: Pick<StockSpec, "total_shares" | "float_shares"> | undefined;
  price: string;
  volume: number;
  mobileTurnoverCents?: string | null;
}

function turnoverRate(volume: number, shares: number | undefined) {
  if (!shares) return "--";
  const percent = volume / shares * 100;
  if (percent > 0 && percent < 0.01) return "<0.01%";
  return `${percent.toFixed(2)}%`;
}

export function StockMetrics({ capital, price, volume, mobileTurnoverCents }: Props) {
  const total = capital && BigInt(capital.total_shares);
  const circulating = capital && BigInt(capital.float_shares);
  const marketValue = (shares: bigint | undefined) => shares === undefined
    ? "--" : `${formatDecimalCentsAsYuan((BigInt(price) * shares).toString())}元`;
  const quantity = (shares: bigint | undefined) => shares === undefined
    ? "--" : <span title={`${shares}股`}>{formatShareCount(shares)}股</span>;
  const rate = turnoverRate(volume, capital?.float_shares);
  return <dl className="stock-metrics" aria-label="个股市值与交易统计" title="股本采用本局配置，市值按当前行情价计算，换手率按当日成交股数除以流通股本计算">
    <div><dt>总市值</dt><dd>{marketValue(total)}</dd></div>
    <div><dt>流通市值</dt><dd>{marketValue(circulating)}</dd></div>
    <div><dt>总股本</dt><dd>{quantity(total)}</dd></div>
    <div><dt>流通股本</dt><dd>{quantity(circulating)}</dd></div>
    {mobileTurnoverCents === undefined
      ? <div><dt>成交量</dt><dd>{formatSharesAsLots(volume)}手</dd></div>
      : <div><dt>成交额</dt><dd>{mobileTurnoverCents === null ? "--" : `${formatDecimalCentsAsYuan(mobileTurnoverCents)}元`}</dd></div>}
    <div><dt>换手率</dt><dd>{rate}</dd></div>
  </dl>;
}
