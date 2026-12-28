/**
 * 统一中文金融量级格式化（ADR-0049，与 Rust `engine::CompactZhQuantity` 逐字符对称）。
 *
 * 使用 BigInt 定点整数运算，避免万亿级数值在 IEEE-754 浮点除法中出现精度漂移。
 */

const WAN = 10_000n;
const YI = 100_000_000n;
const WAN_YI = 1_000_000_000_000n;

function toBigIntInteger(value: number | bigint, label: string): bigint {
  if (typeof value === "bigint") return value;
  if (!Number.isFinite(value) || !Number.isInteger(value)) {
    throw new Error(`${label} 必须是有限整数，实际收到：${String(value)}`);
  }
  if (!Number.isSafeInteger(value)) throw new RangeError(`${label} 超出安全整数范围，请使用 bigint`);
  return BigInt(value);
}

function formatScaledHundredthsZh(
  absHundredths: bigint,
  negative: boolean,
  unit: string,
  alwaysTwoDecimalsSmall: boolean,
  separator: string,
): string {
  const sign = negative && absHundredths > 0n ? "-" : "";
  const whole = absHundredths / 100n;
  const frac = absHundredths % 100n;
  if (whole < WAN) {
    if (alwaysTwoDecimalsSmall || frac !== 0n) {
      return `${sign}${whole.toString()}.${frac.toString().padStart(2, "0")}${separator}${unit}`;
    }
    return `${sign}${whole.toString()}${separator}${unit}`;
  }
  let divisor: bigint;
  let scale: string;
  if (whole >= WAN_YI) {
    divisor = WAN_YI;
    scale = "万亿";
  } else if (whole >= YI) {
    divisor = YI;
    scale = "亿";
  } else {
    divisor = WAN;
    scale = "万";
  }
  const scaledHundredths = (absHundredths + divisor / 2n) / divisor;
  return `${sign}${(scaledHundredths / 100n).toString()}.${(scaledHundredths % 100n).toString().padStart(2, "0")}${separator}${scale}${unit}`;
}

/** 将整数数量（股/份等）按 `<1万` / `万` / `亿` / `万亿` 紧凑格式化。 */
export function formatCompactZhInteger(value: number | bigint, unit = "", separator = ""): string {
  const n = toBigIntInteger(value, "formatCompactZhInteger");
  const negative = n < 0n;
  const abs = negative ? -n : n;
  if (abs < WAN) return `${negative ? "-" : ""}${abs.toString()}${separator}${unit}`;
  return formatScaledHundredthsZh(abs * 100n, negative, unit, false, separator);
}

/** 将股数/份数按 A 股「手」（100 股 = 1 手）紧凑格式化（整手省去 `.00`，碎手保留 2 位小数）。 */
export function formatCompactZhLotsFromShares(shares: number | bigint, unit = "手", separator = ""): string {
  const n = toBigIntInteger(shares, "formatCompactZhLotsFromShares");
  const negative = n < 0n;
  const abs = negative ? -n : n;
  return formatScaledHundredthsZh(abs, negative, unit, false, separator);
}

/** 将以「分」计价的金额（`Money`）按中文量级紧凑格式化（如 `6.25万亿元`、`-5.25万亿元`）。 */
export function formatCompactZhCents(cents: number | bigint, unit = "元", separator = ""): string {
  const n = toBigIntInteger(cents, "formatCompactZhCents");
  const negative = n < 0n;
  const abs = negative ? -n : n;
  return formatScaledHundredthsZh(abs, negative, unit, true, separator);
}
