import { createPrimarySupervisor as createLibosSupervisor, type PrimarySupervisorOptions as LibosOptions } from "../../../../packages/libos/browser/primary-supervisor.ts";
import { parseHostFailure } from "./protocol-failure.ts";

export { allocateFacadeWorkerId, FacadeSpawnError, type FacadePrimaryLayout, type FacadeSubstrate, type SupervisorTimers } from "../../../../packages/libos/browser/primary-supervisor.ts";
export type EngineSupervisorOptions = Omit<LibosOptions, "parseHostFailure" | "workerNamePrefix" | "poolWidth" | "poolAdapter">;

/** 解析 libos-pool 适配器模块地址；兼容根路径、子路径以及相对 base（`./`）下 Worker 位于 `assets/` 目录时的解析，避免拼出双层 `assets/assets/`。 */
export function resolvePoolAdapterUrl(
  baseUrl: string,
  anchorUrl: string,
  diagnostics: boolean,
): string {
  const file = diagnostics ? "libos-pool-diagnostics.mjs" : "libos-pool.mjs";
  const normalizedBase = baseUrl.endsWith("/") ? baseUrl : `${baseUrl}/`;
  const resolvedBase = new URL(normalizedBase, anchorUrl);
  const relativePath = resolvedBase.pathname.endsWith("/assets/") ? file : `assets/${file}`;
  return new URL(relativePath, resolvedBase).href;
}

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
    poolAdapter: diagnostics => resolvePoolAdapterUrl(import.meta.env.BASE_URL, self.location.href ?? self.location.origin, diagnostics), parseHostFailure, workerNamePrefix: "stock-game" });
}
