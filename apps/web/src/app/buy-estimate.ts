import type { GameConfig } from "../types/engine.ts";
import { moneyToBigInt } from "../utils/money.ts";

type Fees = Pick<GameConfig, "commission_rate" | "commission_min">;

// 仅估算本地预占，结算以 engine 回报为准。费率与 engine::config 对照测试共用样本。
const TRANSFER_FEE_RATE = 0.00001;

function roundEven(value: bigint, shift: number): bigint {
  if (shift <= 0) return value << BigInt(-shift);
  const divisor = 1n << BigInt(shift),
    quotient = value / divisor,
    remainder = value % divisor;
  return quotient + (remainder * 2n > divisor || (remainder * 2n === divisor && quotient % 2n !== 0n) ? 1n : 0n);
}
function binaryFloat(value: bigint, exponent: number): [bigint, number] {
  const shift = Math.max(0, value.toString(2).length - 53);
  return [roundEven(value, shift), exponent + shift];
}
/** 与 engine Money::apply_rate 的 binary64 乘法及银行家舍入一致，金额始终用 BigInt。 */
export function applyFeeRate(gross: bigint, rate: number): bigint {
  if (gross < 0n || !Number.isFinite(rate) || rate < 0) throw new Error("费用计算必须使用非负金额与有限非负费率");
  if (rate === 0 || gross === 0n) return 0n;
  if (rate === 1) return gross;
  const buffer = new ArrayBuffer(8),
    view = new DataView(buffer);
  view.setFloat64(0, rate);
  const bits = view.getBigUint64(0);
  const encodedExponent = Number((bits >> 52n) & 2047n);
  const significand = (bits & ((1n << 52n) - 1n)) + (encodedExponent === 0 ? 0n : 1n << 52n);
  const [integer, integerExponent] = binaryFloat(gross, 0);
  const [product, exponent] = binaryFloat(
    integer * significand,
    integerExponent + (encodedExponent === 0 ? -1074 : encodedExponent - 1075),
  );
  return roundEven(product, -exponent);
}
export function buyReservation(gross: bigint, config: Fees): bigint {
  const commission = applyFeeRate(gross, config.commission_rate),
    minimum = moneyToBigInt(config.commission_min);
  return gross + (commission > minimum ? commission : minimum) + applyFeeRate(gross, TRANSFER_FEE_RATE);
}
export function buyingCapacity(cash: string, price: string, config: Fees): bigint {
  const available = moneyToBigInt(cash),
    limit = moneyToBigInt(price);
  if (available < 0n || limit <= 0n) throw new Error("可买计算缺少合法可用资金或价格");
  let low = 0n,
    high = available / limit / 100n;
  while (low < high) {
    const middle = (low + high + 1n) / 2n;
    if (buyReservation(middle * 100n * limit, config) <= available) low = middle;
    else high = middle - 1n;
  }
  return low;
}
