import { useMemo } from "react";
import { STOCK_NAMES } from "../config/defaults.ts";
import type { MarketMonitorAccountKind, MarketMonitorSnapshot } from "../host/market-monitor.ts";
import { centsToYuanText } from "../utils/money.ts";
import "./MarketMonitorPanel.css";

const KIND_LABELS: Readonly<Record<MarketMonitorAccountKind, string>> = {
  Player: "玩家",
  Retail: "散户",
  Inst: "机构",
  Hot: "游资",
};

function formatYuanCompact(centsStr: string): string {
  const cents = BigInt(centsStr);
  const sign = cents < 0n ? "-" : "";
  const abs = cents < 0n ? -cents : cents;
  const yuan = Number(abs) / 100;
  if (yuan >= 1e8) return `${sign}${(yuan / 1e8).toFixed(2)} 亿元`;
  if (yuan >= 1e4) return `${sign}${(yuan / 1e4).toFixed(2)} 万元`;
  return `${sign}${yuan.toFixed(2)} 元`;
}

function formatSharesCompact(sharesStr: string | number): string {
  const value = typeof sharesStr === "number" ? sharesStr : Number(sharesStr);
  if (!Number.isFinite(value)) return String(sharesStr);
  if (value >= 1e8) return `${(value / 1e8).toFixed(2)} 亿股`;
  if (value >= 1e4) return `${(value / 1e4).toFixed(2)} 万股`;
  return `${value.toLocaleString("zh-CN")} 股`;
}

function formatPct(part: number, total: number): string {
  if (total <= 0) return "0.0%";
  return `${((part / total) * 100).toFixed(1)}%`;
}

export interface MarketMonitorPanelProps {
  readonly snapshot: MarketMonitorSnapshot | null;
  readonly loading: boolean;
  readonly error: string | null;
  readonly onRefresh: () => void;
}

/**
 * 市场内部状态每日监控面板（位于设置中心，供玩家与开发者观察全市场资金、空仓人数与持仓结构）。
 */
export function MarketMonitorPanel({ snapshot, loading, error, onRefresh }: MarketMonitorPanelProps) {
  const cashDeltaText = useMemo(() => {
    if (snapshot === null || snapshot.initial_total_cash === null) return null;
    const init = BigInt(snapshot.initial_total_cash);
    const cur = BigInt(snapshot.current_total_cash);
    const diff = cur - init;
    const sign = diff > 0n ? "+" : "";
    const pct = init > 0n ? ` (${sign}${((Number(diff) / Number(init)) * 100).toFixed(3)}%)` : "";
    return `${sign}${formatYuanCompact(diff.toString())}${pct}`;
  }, [snapshot]);

  return (
    <details className="market-monitor-panel" open>
      <summary>市场内部状态监控（每日更新）</summary>
      <div className="market-monitor-body">
        <div className="market-monitor-toolbar">
          <span className="market-monitor-meta">
            {snapshot === null
              ? "尚未加载市场监控快照。"
              : `统计基准：${snapshot.civil_date} · 第 ${snapshot.trading_day} 交易日 · ${
                  snapshot.phase === "DayEnd" ? "日终结算" : "开局 / 恢复基线"
                }（每日日终自动更新一次，非逐 tick 实时）`}
          </span>
          <button type="button" className="market-monitor-refresh" disabled={loading} onClick={onRefresh}>
            {loading ? "加载中…" : "刷新监控"}
          </button>
        </div>

        {error !== null && (
          <p className="market-monitor-error" role="alert">
            市场监控读取失败：{error}
          </p>
        )}

        {snapshot !== null && (
          <>
            <div className="market-monitor-cards" role="region" aria-label="市场资金与空仓总览">
              <div className="market-monitor-card">
                <span className="market-monitor-card-label">开局初始总资金</span>
                <strong className="market-monitor-card-value">
                  {snapshot.initial_total_cash === null ? "读档无初始基准" : formatYuanCompact(snapshot.initial_total_cash)}
                </strong>
                <span className="market-monitor-card-sub">
                  {snapshot.initial_total_cash === null ? "仅新开局记录开局现金基准" : "开局时全市场现金总和"}
                </span>
              </div>
              <div className="market-monitor-card">
                <span className="market-monitor-card-label">当前市场总资金</span>
                <strong className="market-monitor-card-value">{formatYuanCompact(snapshot.current_total_cash)}</strong>
                <span className="market-monitor-card-sub">
                  {cashDeltaText === null ? "全部账户现金合计" : `较开局变化：${cashDeltaText}`}
                </span>
              </div>
              <div className="market-monitor-card">
                <span className="market-monitor-card-label">全市场持仓总市值</span>
                <strong className="market-monitor-card-value">{formatYuanCompact(snapshot.current_total_market_value)}</strong>
                <span className="market-monitor-card-sub">按当日收盘 / 最新价估算</span>
              </div>
              <div className="market-monitor-card">
                <span className="market-monitor-card-label">空仓 / 持仓人数</span>
                <strong className="market-monitor-card-value">
                  {snapshot.empty_position_accounts.toLocaleString("zh-CN")} 空仓
                </strong>
                <span className="market-monitor-card-sub">
                  占 {formatPct(snapshot.empty_position_accounts, snapshot.total_accounts)} · 持仓{" "}
                  {snapshot.holding_accounts.toLocaleString("zh-CN")} 人（共{" "}
                  {snapshot.total_accounts.toLocaleString("zh-CN")} 户）
                </span>
              </div>
            </div>

            <section className="market-monitor-section" aria-label="账户仓位分布">
              <h5>仓位占比分布（持仓市值 / 总资产）</h5>
              <div className="market-monitor-buckets">
                {snapshot.position_buckets.map((bucket) => {
                  const pctNum = snapshot.total_accounts > 0 ? (bucket.account_count / snapshot.total_accounts) * 100 : 0;
                  return (
                    <div key={bucket.label} className="market-monitor-bucket-row">
                      <span className="market-monitor-bucket-label">{bucket.label}</span>
                      <div className="market-monitor-bucket-track" aria-hidden="true">
                        <div className="market-monitor-bucket-fill" style={{ width: `${Math.min(100, pctNum)}%` }} />
                      </div>
                      <span className="market-monitor-bucket-stat">
                        {bucket.account_count.toLocaleString("zh-CN")} 人（{pctNum.toFixed(1)}%）
                      </span>
                    </div>
                  );
                })}
              </div>
            </section>

            <section className="market-monitor-section" aria-label="分群体资金与持仓统计">
              <h5>分群体资金与持仓统计</h5>
              <div className="market-monitor-table-wrap">
                <table className="market-monitor-table">
                  <thead>
                    <tr>
                      <th>类别</th>
                      <th>账户数</th>
                      <th>空仓</th>
                      <th>持仓</th>
                      <th>现金总额</th>
                      <th>持仓市值</th>
                      <th>总持股数</th>
                    </tr>
                  </thead>
                  <tbody>
                    {snapshot.categories.map((cat) => (
                      <tr key={cat.kind}>
                        <th scope="row">{KIND_LABELS[cat.kind]}</th>
                        <td>{cat.account_count.toLocaleString("zh-CN")}</td>
                        <td>
                          {cat.empty_accounts.toLocaleString("zh-CN")} ({formatPct(cat.empty_accounts, cat.account_count)})
                        </td>
                        <td>{cat.holding_accounts.toLocaleString("zh-CN")}</td>
                        <td>{formatYuanCompact(cat.total_cash)}</td>
                        <td>{formatYuanCompact(cat.total_market_value)}</td>
                        <td>{formatSharesCompact(cat.total_shares)}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </section>

            <section className="market-monitor-section" aria-label="分股票持仓概览">
              <h5>分股票持仓概览</h5>
              <div className="market-monitor-table-wrap">
                <table className="market-monitor-table">
                  <thead>
                    <tr>
                      <th>股票</th>
                      <th>参考价</th>
                      <th>持有人数</th>
                      <th>玩家</th>
                      <th>散户</th>
                      <th>机构</th>
                      <th>游资</th>
                    </tr>
                  </thead>
                  <tbody>
                    {snapshot.stocks.map((st) => (
                      <tr key={st.code}>
                        <th scope="row">
                          {STOCK_NAMES[st.code] ?? st.code} {st.code}
                        </th>
                        <td>{centsToYuanText(st.last_price)}</td>
                        <td>{st.holder_accounts.toLocaleString("zh-CN")}</td>
                        <td>{formatSharesCompact(st.player_shares)}</td>
                        <td>{formatSharesCompact(st.retail_shares)}</td>
                        <td>{formatSharesCompact(st.inst_shares)}</td>
                        <td>{formatSharesCompact(st.hot_shares)}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </section>
          </>
        )}
      </div>
    </details>
  );
}
