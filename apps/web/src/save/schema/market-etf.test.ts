import { describe, expect, it } from "vitest"
import { parseEtfMarketConfig } from "./market"

describe("parseEtfMarketConfig 零库存配置与旧存档兼容", () => {
  const base = {
    etf_code: "510300",
    constituents: [
      { code: "600101", weight_bp: 5000 },
      { code: "002156", weight_bp: 5000 },
    ],
    hedging_enabled: true,
  }

  it("接受不含已删除做市商库存字段的新存档配置", () => {
    expect(parseEtfMarketConfig(base, "setup.etf_market")).toEqual(base)
  })

  it("忽略旧存档中已删除的做市商库存/资金/报价字段且不拒绝", () => {
    const legacy = {
      ...base,
      half_spread_bp: 15,
      quote_order_qty: 50_000,
      inventory_skew_bp: 50,
      market_maker_initial_cash: "500000000000",
      market_maker_initial_etf_shares: 200_000_000,
    }
    expect(parseEtfMarketConfig(legacy, "setup.etf_market")).toEqual(base)
  })

  it("仍显式拒绝未声明的非法未知字段", () => {
    expect(() =>
      parseEtfMarketConfig({ ...base, unknown_field: 1 }, "setup.etf_market"),
    ).toThrow(/不是允许字段/)
  })
})
