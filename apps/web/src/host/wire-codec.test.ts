import { describe, expect, it } from "vitest";
import {
  isWireU64Decimal,
  wireAllowedKeys,
  wireCanonicalDecimal,
  wireExactKeys,
  wireIsoDate,
  wireJson,
  wireNonEmptyText,
  wireRecord,
  wireSafeNonNegInt,
  wireSafePosInt,
  wireTrimmedText,
  wireU64Decimal,
} from "./wire-codec.ts";

describe("wire-codec 跨语言边界基础校验器", () => {
  it("wireRecord 仅接受普通对象并拒绝 null/数组/原始值", () => {
    expect(wireRecord({ a: 1 }, "载荷")).toEqual({ a: 1 });
    for (const bad of [null, undefined, [], [1], "x", 123, true]) {
      expect(() => wireRecord(bad, "载荷")).toThrow("载荷 必须是对象");
    }
    expect(() => wireRecord(null, "DTO", TypeError)).toThrow(TypeError);
  });

  it("wireExactKeys 与 wireAllowedKeys 严格拒绝缺字段与多余字段", () => {
    const obj = { a: 1, b: 2 };
    expect(() => wireExactKeys(obj, ["a", "b"], "消息")).not.toThrow();
    expect(() => wireExactKeys(obj, ["a"], "消息")).toThrow("消息 字段不符合协议契约");
    expect(() => wireExactKeys(obj, ["a", "b", "c"], "消息")).toThrow("消息 字段不符合协议契约");

    expect(() => wireAllowedKeys({ a: 1 }, ["a"], ["b"], "消息")).not.toThrow();
    expect(() => wireAllowedKeys({ a: 1, b: 2 }, ["a"], ["b"], "消息")).not.toThrow();
    expect(() => wireAllowedKeys({ b: 2 }, ["a"], ["b"], "消息")).toThrow("消息 字段不符合协议契约");
    expect(() => wireAllowedKeys({ a: 1, c: 3 }, ["a"], ["b"], "消息")).toThrow("消息 字段不符合协议契约");
  });

  it("wireNonEmptyText 与 wireTrimmedText 区分空串与空白串", () => {
    expect(wireNonEmptyText(" ", "字段")).toBe(" ");
    expect(() => wireNonEmptyText("", "字段")).toThrow("字段 必须是非空字符串");
    expect(() => wireTrimmedText("   ", "字段")).toThrow("字段 必须是非空字符串");
    expect(wireTrimmedText("ok", "字段")).toBe("ok");
  });

  it("wireCanonicalDecimal 与 wireU64Decimal 拒绝前导零、负数与 u64 越界", () => {
    expect(wireCanonicalDecimal("0", "generation")).toBe("0");
    expect(wireCanonicalDecimal("42", "generation")).toBe("42");
    for (const bad of ["", "01", "-1", "1.5", 42, null]) {
      expect(() => wireCanonicalDecimal(bad, "generation")).toThrow("generation 必须是规范非负十进制整数");
    }

    expect(isWireU64Decimal("0")).toBe(true);
    expect(isWireU64Decimal("18446744073709551615")).toBe(true);
    expect(isWireU64Decimal("18446744073709551616")).toBe(false);
    expect(isWireU64Decimal("01")).toBe(false);
    expect(isWireU64Decimal(1)).toBe(false);
    expect(wireU64Decimal("18446744073709551615", "cursor")).toBe("18446744073709551615");
    expect(() => wireU64Decimal("18446744073709551616", "cursor")).toThrow("cursor 超出 u64 范围");
    expect(() => wireU64Decimal("01", "cursor")).toThrow("cursor 必须是规范非负十进制字符串");
  });

  it("wireSafeNonNegInt 与 wireSafePosInt 拒绝浮点、负数与非安全整数", () => {
    expect(wireSafeNonNegInt(0, "count")).toBe(0);
    expect(wireSafePosInt(1, "gen")).toBe(1);
    expect(() => wireSafeNonNegInt(-1, "count")).toThrow("count 必须是非负安全整数");
    expect(() => wireSafePosInt(0, "gen")).toThrow("gen 必须是正安全整数");
    expect(() => wireSafeNonNegInt(1.5, "count")).toThrow("count 必须是非负安全整数");
    expect(() => wireSafeNonNegInt(Number.MAX_SAFE_INTEGER + 1, "count")).toThrow("count 必须是非负安全整数");
  });

  it("wireIsoDate 与 wireJson 显式拒绝非法格式", () => {
    expect(wireIsoDate("2030-01-02", "civil_date")).toBe("2030-01-02");
    expect(() => wireIsoDate("2030/01/02", "civil_date")).toThrow("civil_date 必须是 ISO 日期");
    expect(wireJson('{"ok":true}', "消息")).toEqual({ ok: true });
    expect(() => wireJson("{bad", "消息")).toThrow("消息不是合法 JSON");
  });
});
