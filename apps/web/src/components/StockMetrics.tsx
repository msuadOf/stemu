import type { EtfMarketView, StockSpec } from "../types/engine.ts";
import { colorClass, formatDecimalCentsAsYuan, formatSharesAsLots, formatShareCount } from "../utils/format.ts";
import { centsToYuanText } from "../utils/money.ts";
import { computePeRatio, formatTurnoverRate } from "./stock-metrics.ts";
import "./stock-metrics.css";

interface Props {
  capital: Pick<StockSpec, "total_shares" | "float_shares"> | undefined;
  price: string;
  volume: number;
  mobileTurnoverCents?: string | null;
  /** 最新已披露年度（或近 4 季滚动）净利润（元字符串），缺财报时为 null/undefined。 */
  annualNetIncomeYuan?: string | null;
  /** 当前证券为宽基 ETF 时提供后端计算的实时参考净值（IOPV）、折溢价率与动态托管发行份额。 */
  etfMarket?: Pick<EtfMarketView, "iopv" | "premium_bp" | "issued_shares">;
}

function formatEtfPremium(bp: number): string {
  const pct = (bp / 100).toFixed(2);
  if (bp > 0) return `溢价 +${pct}%`;
  if (bp < 0) return `折价 ${pct}%`;
  return "平价 0.00%";
}

export function StockMetrics({ capital, price, volume, mobileTurnoverCents, annualNetIncomeYuan, etfMarket }: Props) {
  const isEtf = etfMarket !== undefined;
  const liveEtfShares = isEtf && etfMarket.issued_shares !== undefined ? BigInt(etfMarket.issued_shares) : undefined;
  // 开放式宽基 ETF 的总份额与流通份额随一级市场实物申购/赎回实时增减，优先展示后端托管库实时份额。
  const total = liveEtfShares ?? (capital && BigInt(capital.total_shares));
  const circulating = liveEtfShares ?? (capital && BigInt(capital.float_shares));
  const marketValue = (shares: bigint | undefined) => shares === undefined
    ? "--" : `${formatDecimalCentsAsYuan((BigInt(price) * shares).toString())}元`;
  const shareUnit = isEtf ? "份" : "股";
  const quantity = (shares: bigint | undefined) => shares === undefined
    ? "--" : <span title={`${shares}${shareUnit}`}>{formatShareCount(shares)}{shareUnit}</span>;
  const effectiveFloatShares =
    isEtf && etfMarket.issued_shares !== undefined ? etfMarket.issued_shares : capital?.float_shares;
  const rate = formatTurnoverRate(volume, effectiveFloatShares);
  const pe = computePeRatio(capital?.total_shares, price, annualNetIncomeYuan);
  const peTitle = annualNetIncomeYuan
    ? "市盈率按总市值除以最新已披露年度/TTM净利润计算"
    : "未开启公司系统或暂无已披露年度/近4季财报，市盈率暂不可用";
  return <dl className="stock-metrics" aria-label={isEtf ? "宽基 ETF 规模与交易统计" : "个股市值与交易统计"} title={isEtf ? "基金份额采用本局配置，规模按当前行情价计算，参考净值（IOPV）由后端按成份股实时加权计算" : "股本采用本局配置，市值按当前行情价计算，换手率按当日成交股数除以流通股本计算"}>
    <div><dt>{isEtf ? "基金规模" : "总市值"}</dt><dd>{marketValue(total)}</dd></div>
    <div><dt>{isEtf ? "流通规模" : "流通市值"}</dt><dd>{marketValue(circulating)}</dd></div>
    <div><dt>{isEtf ? "总份额" : "总股本"}</dt><dd>{quantity(total)}</dd></div>
    <div><dt>{isEtf ? "流通份额" : "流通股本"}</dt><dd>{quantity(circulating)}</dd></div>
    {mobileTurnoverCents === undefined
      ? <div><dt>成交量</dt><dd>{formatSharesAsLots(volume)}手</dd></div>
      : <div><dt>成交额</dt><dd>{mobileTurnoverCents === null ? "--" : `${formatDecimalCentsAsYuan(mobileTurnoverCents)}元`}</dd></div>}
    <div><dt>换手率</dt><dd>{rate}</dd></div>
    {etfMarket !== undefined ? (
      <>
        <div title="宽基 ETF 后端实时计算的参考净值（IOPV），对应分时图紫色线"><dt>参考净值</dt><dd style={{ color: "#8b5cf6" }}>{centsToYuanText(etfMarket.iopv)}元</dd></div>
        <div title="ETF 现价相对实时参考净值（IOPV）的溢价/折价幅度"><dt>折溢价</dt><dd className={colorClass(etfMarket.premium_bp)}>{formatEtfPremium(etfMarket.premium_bp)}</dd></div>
      </>
    ) : (
      <div title={peTitle}><dt>市盈率</dt><dd>{pe}</dd></div>
    )}
  </dl>;
}
