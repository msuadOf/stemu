import type { SessionSetup } from "../types/engine.ts";

/** 最低佣金收取方式：标准 5 元保底 / 免最低佣金（0 元） / 自定义保底金额。 */
export type CommissionMinMode = "standard" | "none" | "custom";

/** 新局交易手续费与印花税配置草稿（在启动选择界面编辑，开局固化进 SessionSetup.config）。 */
export interface TradingFeesDraft {
  /** 是否收取交易佣金（双向）。关闭时 commission_rate=0、commission_min="0"。 */
  readonly commissionEnabled: boolean;
  /** 佣金费率百分比字符串（如 "0.025" 表示 0.025% = 万2.5）。 */
  readonly commissionRatePct: string;
  /** 最低佣金收取规则。 */
  readonly commissionMinMode: CommissionMinMode;
  /** 自定义最低佣金（元，最多两位小数，如 "5.00"）。 */
  readonly commissionMinYuan: string;
  /** 是否收取卖出印花税（仅卖出单向收取）。关闭时 stamp_tax_rate=0。 */
  readonly stampTaxEnabled: boolean;
  /** 卖出印花税百分比字符串（如 "0.05" 表示 0.05% = 千0.5）。 */
  readonly stampTaxRatePct: string;
}

export type TradingFeesPresetId = "a-share-standard" | "low-fee-no-min" | "zero-fees";

export const TRADING_FEES_PRESETS: Readonly<Record<TradingFeesPresetId, { readonly label: string; readonly draft: TradingFeesDraft }>> = {
  "a-share-standard": {
    label: "A 股现行标准",
    draft: {
      commissionEnabled: true,
      commissionRatePct: "0.025",
      commissionMinMode: "standard",
      commissionMinYuan: "5.00",
      stampTaxEnabled: true,
      stampTaxRatePct: "0.05",
    },
  },
  "low-fee-no-min": {
    label: "免五低佣",
    draft: {
      commissionEnabled: true,
      commissionRatePct: "0.01",
      commissionMinMode: "none",
      commissionMinYuan: "0.00",
      stampTaxEnabled: true,
      stampTaxRatePct: "0.05",
    },
  },
  "zero-fees": {
    label: "零税费（不抽血）",
    draft: {
      commissionEnabled: false,
      commissionRatePct: "0",
      commissionMinMode: "none",
      commissionMinYuan: "0.00",
      stampTaxEnabled: false,
      stampTaxRatePct: "0",
    },
  },
};

const MAX_RATE_PCT = 10;
const STANDARD_MIN_COMMISSION_CENTS = "500";
const MAX_COMMISSION_MIN_CENTS = 10_000_000n; // 10 万元上限，防止输入极端数字溢出

export type ParsedTradingFees =
  | {
      readonly kind: "valid";
      readonly commission_rate: number;
      readonly commission_min: string;
      readonly stamp_tax_rate: number;
    }
  | {
      readonly kind: "invalid";
      readonly message: string;
    };

function trimPercentText(rate: number): string {
  if (rate === 0) return "0";
  const pct = rate * 100;
  return Number(pct.toFixed(6)).toString();
}

function centsToYuanText(centsStr: string): string {
  const cents = BigInt(centsStr);
  const whole = cents / 100n;
  const frac = (cents % 100n).toString().padStart(2, "0");
  return `${whole}.${frac}`;
}

function parseRatePercent(raw: string, label: string): { ok: true; rate: number } | { ok: false; message: string } {
  const trimmed = raw.trim();
  if (trimmed === "" || !/^\d+(?:\.\d+)?$/.test(trimmed)) {
    return { ok: false, message: `${label}必须为非负数字（单位 %），收到 "${raw}"` };
  }
  const pct = Number(trimmed);
  if (!Number.isFinite(pct) || pct < 0 || pct > MAX_RATE_PCT) {
    return { ok: false, message: `${label}必须在 0% 到 ${MAX_RATE_PCT}% 之间，收到 ${trimmed}%` };
  }
  return { ok: true, rate: Number((pct / 100).toPrecision(12)) };
}

function parseYuanToCents(raw: string, label: string): { ok: true; cents: string } | { ok: false; message: string } {
  const trimmed = raw.trim();
  if (trimmed === "" || !/^\d+(?:\.\d{1,2})?$/.test(trimmed)) {
    return { ok: false, message: `${label}必须为非负金额（单位元，最多两位小数），收到 "${raw}"` };
  }
  const [wholePart, fracPart = ""] = trimmed.split(".");
  const cents = BigInt(wholePart) * 100n + BigInt(fracPart.padEnd(2, "0"));
  if (cents < 0n || cents > MAX_COMMISSION_MIN_CENTS) {
    return { ok: false, message: `${label}超出合法范围（0–100000 元），收到 ${trimmed} 元` };
  }
  return { ok: true, cents: cents.toString() };
}

/** 从现有 SessionSetup 提取交易税费草稿。 */
export function tradingFeesDraftOf(setup: SessionSetup): TradingFeesDraft {
  const { commission_rate, commission_min, stamp_tax_rate } = setup.config;
  const commissionEnabled = commission_rate > 0 || commission_min !== "0";
  const commissionMinMode: CommissionMinMode =
    commission_min === "0"
      ? "none"
      : commission_min === STANDARD_MIN_COMMISSION_CENTS
        ? "standard"
        : "custom";
  return {
    commissionEnabled,
    commissionRatePct: trimPercentText(commission_rate),
    commissionMinMode,
    commissionMinYuan: centsToYuanText(commission_min),
    stampTaxEnabled: stamp_tax_rate > 0,
    stampTaxRatePct: trimPercentText(stamp_tax_rate),
  };
}

/** 严格解析并校验交易税费草稿；非法输入显式返回错误，不静默回退默认值。 */
export function parseTradingFeesDraft(draft: TradingFeesDraft, stampTaxLockedZero = false): ParsedTradingFees {
  let commission_rate = 0;
  let commission_min = "0";
  if (draft.commissionEnabled) {
    const parsedCommission = parseRatePercent(draft.commissionRatePct, "交易佣金率");
    if (!parsedCommission.ok) return { kind: "invalid", message: parsedCommission.message };
    commission_rate = parsedCommission.rate;
    if (draft.commissionMinMode === "standard") {
      commission_min = STANDARD_MIN_COMMISSION_CENTS;
    } else if (draft.commissionMinMode === "none") {
      commission_min = "0";
    } else {
      const parsedMin = parseYuanToCents(draft.commissionMinYuan, "最低佣金");
      if (!parsedMin.ok) return { kind: "invalid", message: parsedMin.message };
      commission_min = parsedMin.cents;
    }
  }

  let stamp_tax_rate = 0;
  if (!stampTaxLockedZero && draft.stampTaxEnabled) {
    const parsedStamp = parseRatePercent(draft.stampTaxRatePct, "卖出印花税率");
    if (!parsedStamp.ok) return { kind: "invalid", message: parsedStamp.message };
    stamp_tax_rate = parsedStamp.rate;
  }

  return {
    kind: "valid",
    commission_rate,
    commission_min,
    stamp_tax_rate,
  };
}

/** 将校验通过的交易税费草稿写入新局 SessionSetup；非法草稿直接抛错。 */
export function applyTradingFeesDraft(
  setup: SessionSetup,
  draft: TradingFeesDraft,
  stampTaxLockedZero = false,
): SessionSetup {
  const parsed = parseTradingFeesDraft(draft, stampTaxLockedZero);
  if (parsed.kind !== "valid") {
    throw new Error(parsed.message);
  }
  return {
    ...setup,
    config: {
      ...setup.config,
      commission_rate: parsed.commission_rate,
      commission_min: parsed.commission_min,
      stamp_tax_rate: parsed.stamp_tax_rate,
    },
  };
}

/** 生成用于启动摘要或局内只读配置的税费说明。 */
export function formatTradingFeesSummary(config: SessionSetup["config"]): string {
  const commissionText =
    config.commission_rate === 0 && config.commission_min === "0"
      ? "佣金免收（0%）"
      : `双边佣金 ${trimPercentText(config.commission_rate)}%（${
          config.commission_min === "0" ? "免最低" : `最低 ${centsToYuanText(config.commission_min)} 元`
        }）`;
  const stampText =
    config.stamp_tax_rate === 0
      ? "印花税免收（0%）"
      : `卖出印花税 ${trimPercentText(config.stamp_tax_rate)}%`;
  return `${commissionText} · ${stampText} · 双边过户费 0.001%`;
}
