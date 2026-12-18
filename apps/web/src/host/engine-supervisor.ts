import { createPrimarySupervisor as createLibosSupervisor, type PrimarySupervisorOptions as LibosOptions } from "../../../../packages/libos/browser/primary-supervisor.ts";
import { parseHostFailure } from "./protocol-failure.ts";

export { allocateFacadeWorkerId, FacadeSpawnError, type FacadePrimaryLayout, type FacadeSubstrate, type SupervisorTimers } from "../../../../packages/libos/browser/primary-supervisor.ts";
export type EngineSupervisorOptions = Omit<LibosOptions, "parseHostFailure" | "workerNamePrefix" | "poolWidth" | "poolAdapter">;

/** 宿主注入协议错误解析；线程、槽位和关停机制均由 LibOS 管理。 */
export function createEngineSupervisor(options: EngineSupervisorOptions) {
  return createLibosSupervisor({ ...options,
    onFatalFailure(detail) {
      const context = detail.context;
      const fields = context !== null && typeof context === "object" && !Array.isArray(context)
        ? context : context === undefined ? {} : { original: context };
      options.onFatalFailure({ ...detail, context: { last_committed_tick: "unknown", ...fields } });
    },
    poolWidth: () => Math.min(4, navigator.hardwareConcurrency),
    poolAdapter: diagnostics => new URL(import.meta.env.BASE_URL + (diagnostics ? "assets/libos-pool-diagnostics.mjs" : "assets/libos-pool.mjs"), self.location.href ?? self.location.origin).href, parseHostFailure, workerNamePrefix: "stock-game" });
}
