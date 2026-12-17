import { monotonicNow, timeOrigin } from "../../../../packages/libos/browser/host-time.ts";
// 同一关停事务：归档退出之后仍须留出 Rust join、reclaimer 和终态 release 的预算。
export const WASM_SHUTDOWN_BUDGET_MS = 6_000;
export const CHECKPOINT_EXIT_BUDGET_MS = 5_000;
// 首次启动归档 Worker 需下载脚本、实例化 WASM 并激活 IndexedDB，弱网环境下不能复用 5 秒关停预算。
export const CHECKPOINT_READY_BUDGET_MS = 25_000;
export const shutdownClock = (): number => timeOrigin() + monotonicNow();
