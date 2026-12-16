import type { FeatureSupport } from "../types/generated/FeatureSupport.ts";
import type { NewGameFeatureSupport } from "../types/generated/NewGameFeatureSupport.ts";

export type { FeatureSupport, NewGameFeatureSupport };

/** 新局功能键，顺序即设置菜单展示顺序。 */
export const NEW_GAME_FEATURE_KEYS = [
  "company_system_simple",
  "company_system_simulation",
  "dividend_tax_flat_withholding",
  "dividend_tax_ashare_individual",
  "dividend_tax_exempt",
  "rights_offering",
  "issuer_repurchase",
  "monthly_reports",
] as const satisfies readonly (keyof NewGameFeatureSupport)[];

export type NewGameFeatureKey = typeof NEW_GAME_FEATURE_KEYS[number];

function parseFeature(value: unknown, path: string): FeatureSupport {
  if (value === null || typeof value !== "object" || Array.isArray(value)) throw new TypeError(`${path} 必须是对象`);
  const source = value as Record<string, unknown>;
  if (source.status === "supported" && Object.keys(source).length === 1) return { status: "supported" };
  if (source.status === "unsupported" && Object.keys(source).length === 2 && typeof source.reason === "string" && source.reason.trim().length > 0) {
    return { status: "unsupported", reason: source.reason };
  }
  throw new TypeError(`${path} 不符合功能支持契约`);
}

/** 严格解析宿主声明：缺键、多键或空原因均显式失败，不以“默认支持”兜底。 */
export function parseNewGameFeatureSupport(value: unknown, path = "newGameFeatures"): NewGameFeatureSupport {
  if (value === null || typeof value !== "object" || Array.isArray(value)) throw new TypeError(`${path} 必须是对象`);
  const source = value as Record<string, unknown>;
  const keys = Object.keys(source);
  if (keys.length !== NEW_GAME_FEATURE_KEYS.length || NEW_GAME_FEATURE_KEYS.some(key => !Object.hasOwn(source, key))) {
    throw new TypeError(`${path} 字段不符合契约：需要 ${NEW_GAME_FEATURE_KEYS.join("、")}`);
  }
  return Object.fromEntries(NEW_GAME_FEATURE_KEYS.map(key => [key, parseFeature(source[key], `${path}.${key}`)])) as NewGameFeatureSupport;
}

/** 宿主未声明时的保守口径：全部视为不支持并说明原因（高级选项禁用，默认新局不受影响）。 */
export function undeclaredNewGameFeatures(reason: string): NewGameFeatureSupport {
  return Object.fromEntries(NEW_GAME_FEATURE_KEYS.map(key => [key, { status: "unsupported", reason }])) as NewGameFeatureSupport;
}

/**
 * 启动选择界面（尚未连接引擎宿主时）使用的当前引擎功能基线，
 * 与 `packages/engine/src/features.rs::new_game_feature_support()` 逐字段对齐。
 * 真正创建新局时，引擎仍会对所有选项做权威校验，不支持时显式报错。
 */
export const DEFAULT_STARTUP_NEW_GAME_FEATURES: NewGameFeatureSupport = {
  company_system_simple: { status: "supported" },
  company_system_simulation: { status: "unsupported", reason: "公司系统 Simulation 模式尚未实现" },
  dividend_tax_flat_withholding: { status: "supported" },
  dividend_tax_ashare_individual: { status: "supported" },
  dividend_tax_exempt: { status: "supported" },
  rights_offering: {
    status: "unsupported",
    reason: "runtime 宿主的配股结算尚未接通（需要真实账户静点），开启后首个日结会被拒绝",
  },
  issuer_repurchase: { status: "supported" },
  monthly_reports: { status: "supported" },
};

/** 不支持时返回原因，支持时返回 null。 */
export function unsupportedReason(features: NewGameFeatureSupport, key: NewGameFeatureKey): string | null {
  const feature = features[key];
  return feature.status === "unsupported" ? feature.reason : null;
}
