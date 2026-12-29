import { useState } from "react";
import type { EtfMarketView, StabilizationFundView, StabilizationMode } from "../types/engine.ts";
import { formatDecimalCentsAsYuan } from "../utils/format.ts";
import { formatCompactZhInteger } from "../utils/format-compact-zh.ts";
import { centsToYuanText } from "../utils/money.ts";

export interface EtfStabilizationStatusProps {
  readonly etfMarket?: EtfMarketView;
  readonly stabilizationFund?: StabilizationFundView;
}

const MODE_LABELS: Record<StabilizationMode, string> = {
  Idle: "观望",
  Support: "托底买入中",
  CoolDown: "过热降温中",
  Rebalance: "温和回补中",
};

function formatBpPercent(bp: number): string {
  const sign = bp > 0 ? "+" : "";
  return `${sign}${(bp / 100).toFixed(2)}%`;
}

/**
 * 市场概览顶部轻量状态条：
 * - 展示宽基 ETF 实时参考净值（IOPV）、折溢价率与免印花税标签；
 * - 展示平准基金轻量状态徽章（观望 / 托底买入中 / 过热降温中 / 库存已空），
 *   现金储备、持仓成本与累计买卖额收敛在可展开的折叠详情区。
 */
export function EtfStabilizationStatus({
  etfMarket,
  stabilizationFund,
}: EtfStabilizationStatusProps) {
  const [detailsOpen, setDetailsOpen] = useState(false);

  if (etfMarket === undefined && stabilizationFund === undefined) {
    return null;
  }

  const badgeText =
    stabilizationFund === undefined
      ? null
      : stabilizationFund.inventory_exhausted
        ? "平准基金：库存已空"
        : `平准基金：${MODE_LABELS[stabilizationFund.mode]}`;

  return (
    <div className="etf-stabilization-banner" aria-label="宽基 ETF 与平准基金状态">
      <div className="etf-stabilization-summary">
        {etfMarket !== undefined && (
          <span className="etf-iopv-chip" title="宽基 ETF 实时参考净值与折溢价（卖出免征印花税）">
            <strong>{etfMarket.code} ETF</strong>
            <span> IOPV {centsToYuanText(etfMarket.iopv)} 元</span>
            <span> 折溢价 {formatBpPercent(etfMarket.premium_bp)}</span>
            <span> · 免印花税</span>
          </span>
        )}
        {stabilizationFund !== undefined && badgeText !== null && (
          <button
            type="button"
            className={`stabilization-badge stabilization-mode-${stabilizationFund.mode.toLowerCase()}`}
            aria-expanded={detailsOpen}
            onClick={() => setDetailsOpen((open) => !open)}
          >
            {badgeText} {detailsOpen ? "▴" : "▾"}
          </button>
        )}
      </div>
      {detailsOpen && stabilizationFund !== undefined && (
        <dl className="stabilization-details">
          <div>
            <dt>中期锚定基准价</dt>
            <dd>{centsToYuanText(stabilizationFund.anchor_price)} 元</dd>
          </div>
          <div>
            <dt>可用现金储备</dt>
            <dd>{formatDecimalCentsAsYuan(stabilizationFund.cash)}元</dd>
          </div>
          <div>
            <dt>当前持仓 / 可卖</dt>
            <dd>
              {formatCompactZhInteger(stabilizationFund.shares, "份")} /{" "}
              {formatCompactZhInteger(stabilizationFund.sellable_shares, "份")}
            </dd>
          </div>
          <div>
            <dt>持仓均价</dt>
            <dd>
              {stabilizationFund.avg_cost !== undefined
                ? `${centsToYuanText(stabilizationFund.avg_cost)} 元`
                : "--"}
            </dd>
          </div>
          <div>
            <dt>{stabilizationFund.partial_turnover === undefined ? "当日动作估算" : "当日成交"}（买入 / 卖出）</dt>
            <dd>
              {formatDecimalCentsAsYuan(stabilizationFund.daily_buy_amount)} /{" "}
              {formatDecimalCentsAsYuan(stabilizationFund.daily_sell_amount)}元
            </dd>
          </div>
          <div>
            <dt>{stabilizationFund.partial_turnover === undefined
              ? "累计动作估算"
              : stabilizationFund.partial_turnover ? "旧档升级后累计成交" : "累计成交"}（买入 / 卖出）</dt>
            <dd>
              {formatDecimalCentsAsYuan(stabilizationFund.total_buy_amount)} /{" "}
              {formatDecimalCentsAsYuan(stabilizationFund.total_sell_amount)}元
            </dd>
          </div>
        </dl>
      )}
    </div>
  );
}
