import type { SessionSetup } from "../types/engine.ts";
import type { SetupFieldValue } from "../types/generated/SetupFieldValue.ts";
import type { SetupSchema } from "../types/generated/SetupSchema.ts";
import type { SetupValidationError } from "../types/generated/SetupValidationError.ts";
import { pagesEngine, retryPagesEngine } from "./pages-engine.ts";
import { credentialServerKey } from "./remote-auth.ts";

/** 后端拒绝初始化表单值时抛出的结构化错误（携带字段级报错）。 */
export class SetupResolveError extends Error {
  readonly fieldErrors: Readonly<Record<string, string>>;

  constructor(message: string, fieldErrors: Readonly<Record<string, string>> = {}) {
    super(message);
    this.name = "SetupResolveError";
    this.fieldErrors = fieldErrors;
  }
}

/** 初始化设置 Schema 后端客户端抽象（WASM / Tauri / Remote Server 共享同一接口）。 */
export interface SetupSchemaClient {
  fetchSchema(): Promise<SetupSchema>;
  resolveSetup(
    baseSetup: SessionSetup,
    values: Readonly<Record<string, SetupFieldValue>>,
  ): Promise<SessionSetup>;
  /** 可选：用户主动点击重新加载时，重置底层缓存/预热句柄。 */
  reset?(): void;
}

/** 严格校验后端返回的 SetupSchema 结构；格式异常时显式抛错，不静默回退。 */
export function parseSetupSchema(raw: unknown): SetupSchema {
  if (raw === null || typeof raw !== "object" || Array.isArray(raw)) {
    throw new TypeError("初始化设置 Schema 响应必须是对象");
  }
  const obj = raw as Record<string, unknown>;
  if (typeof obj.schema_version !== "number" || !Number.isInteger(obj.schema_version) || obj.schema_version < 1) {
    throw new TypeError("初始化设置 Schema 缺少合法的 schema_version");
  }
  if (typeof obj.title !== "string" || typeof obj.description !== "string" || !Array.isArray(obj.groups)) {
    throw new TypeError("初始化设置 Schema 缺少 title / description / groups");
  }
  return obj as unknown as SetupSchema;
}

function toSetupResolveError(raw: unknown, fallbackPrefix: string): SetupResolveError {
  if (raw instanceof SetupResolveError) return raw;
  if (raw !== null && typeof raw === "object") {
    const obj = raw as Partial<SetupValidationError>;
    if (typeof obj.message === "string") {
      const fieldErrors: Record<string, string> = {};
      if (obj.field_errors !== undefined && obj.field_errors !== null && typeof obj.field_errors === "object") {
        for (const [k, v] of Object.entries(obj.field_errors)) {
          if (typeof v === "string") fieldErrors[k] = v;
        }
      }
      return new SetupResolveError(obj.message, fieldErrors);
    }
  }
  const text = raw instanceof Error ? raw.message : String(raw);
  return new SetupResolveError(`${fallbackPrefix}：${text}`);
}

type WasmSetupBindings = {
  default: (input?: { module_or_path?: WebAssembly.Module | URL }) => Promise<unknown>;
  new_game_setup_schema?: () => unknown;
  resolve_new_game_setup?: (baseSetup: SessionSetup, values: Readonly<Record<string, SetupFieldValue>>) => unknown;
};

let wasmReadyPromise: Promise<WasmSetupBindings> | null = null;

async function ensureWasmSetupBindings(): Promise<WasmSetupBindings> {
  if (wasmReadyPromise !== null) return wasmReadyPromise;
  wasmReadyPromise = (async () => {
    const bindings = (await import("../../wasm-pkg/web_wasm.js")) as unknown as WasmSetupBindings;
    const precompiled = pagesEngine();
    if (precompiled !== undefined) {
      const module = await precompiled;
      await bindings.default({ module_or_path: module });
    } else {
      const wasmUrl = new URL("../../wasm-pkg/web_wasm_bg.wasm", import.meta.url);
      await bindings.default({ module_or_path: wasmUrl });
    }
    if (typeof bindings.new_game_setup_schema !== "function" || typeof bindings.resolve_new_game_setup !== "function") {
      throw new Error("当前 WASM 构建产物缺少 new_game_setup_schema / resolve_new_game_setup 导出，请重新构建 web-wasm");
    }
    return bindings;
  })().catch((error) => {
    wasmReadyPromise = null;
    throw error;
  });
  return wasmReadyPromise;
}

/** 浏览器本地 WASM 后端的初始化 Schema 客户端。 */
export function createWasmSetupSchemaClient(): SetupSchemaClient {
  return {
    reset() {
      wasmReadyPromise = null;
      retryPagesEngine();
    },
    async fetchSchema() {
      const bindings = await ensureWasmSetupBindings();
      return parseSetupSchema(bindings.new_game_setup_schema!());
    },
    async resolveSetup(baseSetup, values) {
      const bindings = await ensureWasmSetupBindings();
      try {
        return bindings.resolve_new_game_setup!(baseSetup, values) as SessionSetup;
      } catch (failure) {
        throw toSetupResolveError(failure, "WASM 校验初始化设置失败");
      }
    },
  };
}

/** Tauri 桌面端本地原生后端的初始化 Schema 客户端。 */
export function createTauriSetupSchemaClient(): SetupSchemaClient {
  return {
    async fetchSchema() {
      const { invoke } = await import("@tauri-apps/api/core");
      return parseSetupSchema(await invoke<unknown>("new_game_setup_schema"));
    },
    async resolveSetup(baseSetup, values) {
      const { invoke } = await import("@tauri-apps/api/core");
      try {
        return await invoke<SessionSetup>("resolve_new_game_setup", {
          baseSetup,
          values,
        });
      } catch (failure) {
        throw toSetupResolveError(failure, "桌面引擎校验初始化设置失败");
      }
    },
  };
}

/** 远程 Rust Server 的初始化 Schema 客户端（GET /api/setup-schema & POST /api/setup-resolve）。 */
export function createRemoteSetupSchemaClient(
  baseUrl: string,
  fetchFn: typeof fetch = globalThis.fetch.bind(globalThis),
): SetupSchemaClient {
  const normalizedBaseUrl = credentialServerKey(baseUrl);
  return {
    async fetchSchema() {
      let response: Response;
      try {
        response = await fetchFn(`${normalizedBaseUrl}/api/setup-schema`, { method: "GET" });
      } catch {
        throw new Error(`无法连接远程 Server (${normalizedBaseUrl}/api/setup-schema) 获取初始化选项`);
      }
      if (!response.ok) {
        throw new Error(`远程 Server 返回 HTTP ${response.status}（获取初始化选项失败）`);
      }
      let json: unknown;
      try {
        json = await response.json();
      } catch {
        throw new Error("远程 Server /api/setup-schema 返回的不是合法 JSON");
      }
      return parseSetupSchema(json);
    },
    async resolveSetup(baseSetup, values) {
      let response: Response;
      try {
        response = await fetchFn(`${normalizedBaseUrl}/api/setup-resolve`, {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ base_setup: baseSetup, values }),
        });
      } catch {
        throw new Error(`无法连接远程 Server (${normalizedBaseUrl}/api/setup-resolve) 校验初始化选项`);
      }
      let json: unknown;
      try {
        json = await response.json();
      } catch {
        throw new Error(`远程 Server /api/setup-resolve (HTTP ${response.status}) 返回的不是合法 JSON`);
      }
      if (!response.ok) {
        throw toSetupResolveError(json, `远程 Server 拒绝初始化设置 (HTTP ${response.status})`);
      }
      if (json === null || typeof json !== "object" || !("setup" in json)) {
        throw new Error("远程 Server /api/setup-resolve 响应缺少 setup 字段");
      }
      return (json as { setup: SessionSetup }).setup;
    },
  };
}
