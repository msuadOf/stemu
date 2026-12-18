/**
 * 跨语言边界（WASM / Server REST+WS / Tauri IPC）共享运行时校验原语。
 *
 * 目标：
 * - 收口各宿主模块中重复手写的 `record` / `exact` / `optionalExact` / `text` / `generation` / `decimal` 样板；
 * - 遵守铁律二（防御式编程）：绝不静默 fallback，所有缺字段、多余字段、非法类型、前导零与越界值均显式抛错。
 */

export type WireRecord = Readonly<Record<string, unknown>>;
export type ErrorConstructor = new (message: string) => Error;

const CANONICAL_DECIMAL_RE = /^(0|[1-9]\d*)$/;
const ISO_DATE_RE = /^\d{4}-\d{2}-\d{2}$/;
const MAX_U64 = 18_446_744_073_709_551_615n;

export function isWireRecord(value: unknown): value is WireRecord {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

export function wireRecord(
  value: unknown,
  where: string,
  ErrCtor: ErrorConstructor = Error,
  message = `${where} 必须是对象`,
): WireRecord {
  if (!isWireRecord(value)) {
    throw new ErrCtor(message);
  }
  return value;
}

export function wireExactKeys(
  source: WireRecord,
  keys: readonly string[],
  where: string,
  message = `${where} 字段不符合协议契约`,
  ErrCtor: ErrorConstructor = Error,
): void {
  let ownCount = 0;
  for (const key in source) {
    if (Object.hasOwn(source, key)) ownCount += 1;
  }
  if (ownCount !== keys.length) {
    throw new ErrCtor(message);
  }
  for (let index = 0; index < keys.length; index += 1) {
    if (!Object.hasOwn(source, keys[index]!)) {
      throw new ErrCtor(message);
    }
  }
}

export function wireAllowedKeys(
  source: WireRecord,
  required: readonly string[],
  optional: readonly string[],
  where: string,
  message = `${where} 字段不符合协议契约`,
  ErrCtor: ErrorConstructor = Error,
): void {
  const actual = Object.keys(source);
  if (
    required.some((key) => !Object.hasOwn(source, key))
    || actual.some((key) => !required.includes(key) && !optional.includes(key))
  ) {
    throw new ErrCtor(message);
  }
}

export function wireNonEmptyText(
  value: unknown,
  where: string,
  ErrCtor: ErrorConstructor = Error,
): string {
  if (typeof value !== "string" || value.length === 0) {
    throw new ErrCtor(`${where} 必须是非空字符串`);
  }
  return value;
}

export function wireTrimmedText(
  value: unknown,
  where: string,
  ErrCtor: ErrorConstructor = Error,
): string {
  if (typeof value !== "string" || value.trim().length === 0) {
    throw new ErrCtor(`${where} 必须是非空字符串`);
  }
  return value;
}

export function wireCanonicalDecimal(value: unknown, where: string): string {
  if (typeof value !== "string" || !CANONICAL_DECIMAL_RE.test(value)) {
    throw new Error(`${where} 必须是规范非负十进制整数`);
  }
  return value;
}

export function isWireU64Decimal(value: unknown): value is string {
  return typeof value === "string"
    && value.length <= 20
    && CANONICAL_DECIMAL_RE.test(value)
    && BigInt(value) <= MAX_U64;
}

export function wireU64Decimal(
  value: unknown,
  where: string,
  message?: string,
): string {
  if (typeof value !== "string" || value.length > 20 || !CANONICAL_DECIMAL_RE.test(value)) {
    throw new Error(message ?? `${where} 必须是规范非负十进制字符串`);
  }
  if (BigInt(value) > MAX_U64) {
    throw new Error(message ?? `${where} 超出 u64 范围`);
  }
  return value;
}

export function wireSafeNonNegInt(
  value: unknown,
  where: string,
  ErrCtor: ErrorConstructor = Error,
): number {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0) {
    throw new ErrCtor(`${where} 必须是非负安全整数`);
  }
  return value;
}

export function wireSafePosInt(
  value: unknown,
  where: string,
  ErrCtor: ErrorConstructor = Error,
): number {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 1) {
    throw new ErrCtor(`${where} 必须是正安全整数`);
  }
  return value;
}

export function wireIsoDate(value: unknown, where: string): string {
  if (typeof value !== "string" || !ISO_DATE_RE.test(value)) {
    throw new Error(`${where} 必须是 ISO 日期`);
  }
  return value;
}

export function wireJson(raw: string, where: string): unknown {
  try {
    return JSON.parse(raw);
  } catch (error) {
    throw new Error(`${where}不是合法 JSON：${error instanceof Error ? error.message : String(error)}`);
  }
}
