import { useEffect, useState } from "react";
import { useSetupSchemaForm } from "../components/useSetupSchemaForm.ts";
import type { SetupSchemaClient } from "../host/setup-schema-client.ts";
import type { SessionSetup } from "../types/engine.ts";
import type { SetupFieldValue } from "../types/generated/SetupFieldValue.ts";
import type { StrategyMode } from "../types/generated/StrategyMode.ts";

const SIMPLE_LOCKS = new Map<string, SetupFieldValue>([
  ["float.hot_pct", { type: "number", value: 0 }],
  ["etf.enabled", { type: "bool", value: false }],
  ["etf.stabilization_enabled", { type: "bool", value: false }],
  ["company.enabled", { type: "bool", value: false }],
]);

/** 仅调整新局基础参数。编辑过的表单值随后由宿主按 SetupSchema 解析。 */
export function simpleBaseSetup(base: SessionSetup): SessionSetup {
  const count = base.stocks.length;
  const allocation = base.float_allocation.between_kinds;
  const setup: SessionSetup = {
    ...base,
    config: { ...base.config, strategy_mode: "simple" },
    npcs: { ...base.npcs, retail_count: count, inst_count: count, hot_count: 0 },
    float_allocation: {
      ...base.float_allocation,
      between_kinds: allocation === "Random" ? allocation : { Percentage: { ...allocation.Percentage, hot: 0 } },
    },
  };
  verifyStrategy(setup, "simple");
  return setup;
}

/** 拒绝旧宿主忽略 strategy_mode 或返回冲突配置，避免玩家按另一模式开局。 */
export function verifyStrategy(setup: SessionSetup, mode: StrategyMode): void {
  const actual = "strategy_mode" in setup.config ? setup.config.strategy_mode : "real";
  if (actual !== mode) {
    throw new Error(`宿主未返回所选的 ${mode === "simple" ? "Simple" : "Real"} 策略，请检查引擎版本后重试。`);
  }
  if (mode === "real") return;
  const count = setup.stocks.length;
  if (!count || setup.stocks.some((s) => s.category === "BroadMarketEtf") ||
    setup.etf_market || setup.stabilization_fund || setup.company_system ||
    setup.company_operations || setup.groups?.length) {
    throw new Error("Simple 仅支持个股，请关闭 ETF、平准基金、公司系统与集团，或切回 Real。");
  }
  if (setup.stocks.some((s) => s.float_shares < 2)) {
    throw new Error("Simple 每只股票至少需要 2 股流通股，请调整流通盘或切回 Real。");
  }
  const { retail_count, inst_count, hot_count } = setup.npcs;
  if (retail_count !== count || inst_count !== count || hot_count !== 0) {
    throw new Error("Simple 每只股票需要 1 个机构账户和 1 个散户账户，不能有游资账户，请检查引擎版本。");
  }
  const allocation = setup.float_allocation.between_kinds;
  if (allocation !== "Random") {
    const { retail, inst, hot } = allocation.Percentage;
    if (!(retail > 0 && inst > 0 && hot === 0)) {
      throw new Error("Simple 的散户、机构权重必须大于 0，游资权重必须为 0。请调整初始持仓分配。");
    }
  }
}

export function useNewGameForm(client: SetupSchemaClient | null) {
  const form = useSetupSchemaForm(client);
  const [mode, setMode] = useState<StrategyMode>("real");
  useEffect(() => { setMode("real"); }, [client]);
  // 只在展示与提交时投影强制项，不写入 Real 草稿，切回时恢复玩家原选择。
  const values = { ...form.values };
  let schema = form.schema;
  if (mode === "simple" && schema !== null) {
    schema = {
      ...schema,
      groups: schema.groups.map((group) => ({
        ...group,
        fields: group.fields.map((field) => {
          const locked = SIMPLE_LOCKS.get(field.id);
          if (locked === undefined) return field;
          values[field.id] = locked;
          return { ...field, disabled_reason: "Simple 已锁定此项，切回 Real 可修改。" };
        }),
      })),
    };
  }

  async function resolve(base: SessionSetup): Promise<SessionSetup> {
    if (mode === "simple" && values["float.between_kinds"]?.value === "Percentage") {
      for (const id of ["float.retail_pct", "float.inst_pct"]) {
        const weight = values[id];
        if (weight?.type !== "number" || !(weight.value > 0)) {
          throw new Error("Simple 要求散户和机构权重都大于 0，请调整初始持仓分配或选择随机分配。");
        }
      }
    }
    const setup = await form.resolve(mode === "simple" ? simpleBaseSetup(base) : base, values);
    verifyStrategy(setup, mode);
    return setup;
  }

  return { ...form, schema, values, mode, setMode, resolve };
}
