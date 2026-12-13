import { importWorker } from "./import-worker.test-support.ts";
import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { test } from "vitest";
import { WorkerTransportFixture } from "./worker-transport.test-support.ts";

test("生产 Worker init 把原输入交唯一initializer，配置前create拒绝且ready晚于确认", { timeout: 10000 }, async () => {
  const key = Symbol.for("stock-game-worker-facade-init-test");
  const posted: Record<string, unknown>[] = [], initialized: unknown[] = [], created: unknown[] = [];
  let handler!: (event: { data: Record<string, unknown> }) => void;
  let release!: () => void, configured = false;
  const wait = new Promise<void>((resolve) => { release = resolve; });
  const setup = { marker: "same-setup" };
  const memory = new WebAssembly.Memory({ initial: 1, maximum: 2, shared: true });
  const substrate = { memory, module: new WebAssembly.Module(new Uint8Array([0,97,115,109,1,0,0,0])), diagnostics: false };
  const saved = new Map<PropertyKey, PropertyDescriptor | undefined>();
  function replace(name: PropertyKey, value: unknown) { saved.set(name, Object.getOwnPropertyDescriptor(globalThis, name)); Object.defineProperty(globalThis, name, { value, configurable: true }); }
  const transport = new WorkerTransportFixture();
  const state = { initialized, created, setup, substrate, load: async (): Promise<unknown> => { throw new Error("load 未接线"); }, async initialize(input: unknown) { initialized.push(input); await this.load(); await wait; configured = true; return substrate; }, requireConfigured() { if (!configured) throw new Error("fixture not configured"); return { setup, substrate, restoring: false }; }, dispose() {} };
  replace(key, state);
  replace("self", { crossOriginIsolated: true, postMessage(message: Record<string, unknown>) { posted.push(message); }, addEventListener(_type: string, callback: typeof handler) { handler = callback; } });
  replace("fetch", async () => new Response(Uint8Array.from([0,97,115,109,1,0,0,0]), { headers: { "Content-Type": "application/wasm" } }));
  let readyTimer: ReturnType<typeof setTimeout> | undefined;
  let readyListener: ((event: MessageEvent<unknown>) => void) | undefined;
  const hooks = registerHooks({
    resolve(specifier, context, next) {
      if (specifier === "./facade-engine-initialize.ts" || specifier === "../../wasm-pkg/web_wasm.js") return { url: `virtual:facade-init:${specifier}`, shortCircuit: true };
      return next(specifier, context);
    },
    load(url, context, next) {
      if (url === "virtual:facade-init:./facade-engine-initialize.ts") return { format: "module", shortCircuit: true, source: 'export function createFacadeEngineInitializer(options) { const f=globalThis[Symbol.for("stock-game-worker-facade-init-test")]; f.load=options.load; return f; }' };
      if (url === "virtual:facade-init:../../wasm-pkg/web_wasm.js") return { format: "module", shortCircuit: true, source: 'const f=globalThis[Symbol.for("stock-game-worker-facade-init-test")]; export default async()=>f.substrate; export function start_wasm_reclaimer(){}; export function close_wasm_reclaimer(){return true}; export function create_session(setup){f.created.push(setup);return 1}; export function host_capabilities(){return {npcDecisionDiagnostics:false}}; export function ingress_token(){return 1}; export function snapshot(){return {}}; export function civil_date(){return "2030-01-02"}' };
      const loaded = next(url, context);
      if (url.includes("wasm-worker.ts?facade-init")) return { ...loaded, source: String(loaded.source).replaceAll("import.meta.env", '({DEV:false,MODE:"e2e"})') };
      return loaded;
    },
  });
  try {
    const workerUrl = "./wasm-worker.ts?facade-init";
    await importWorker(workerUrl);
    if (handler === undefined) throw new Error("WASM Worker bootstrap listener 未安装");
    transport.bindPrimaryTransport(handler as (event: MessageEvent<unknown>) => void, 1);
    const workerPort = transport.channels[0]!.port2 as unknown as MessagePort;
    const originalPost = workerPort.postMessage.bind(workerPort);
    workerPort.postMessage = (message: unknown) => { posted.push(message as Record<string, unknown>); originalPost(message); };
    const ownerBusinessPort = transport.channels[0]!.port1 as unknown as MessagePort;
    const send = async (message: unknown) => {
      transport.dispatch(ownerBusinessPort, message);
      for (let count = 0; count < 8; count++) await new Promise((resolve) => setImmediate(resolve));
    };
    const input = { type: "init", setup, controlPort: transport.channels[1]!.port2 as unknown as MessagePort };
    await send({ type: "init", setup });
    for (let count = 0; count < 8; count++) await new Promise((resolve) => setImmediate(resolve));
    assert.deepEqual(initialized, [input]); assert.deepEqual(posted, [{ type: "initializationProgress", phase: "engine" }]);
    await send({ type: "create", setup: { marker: "wrong-second-copy" }, seed: 1n });
    for (let count = 0; count < 8; count++) await new Promise((resolve) => setImmediate(resolve));
    assert.equal(created.length, 0); assert.equal(posted.at(-1)?.type, "failure");
    posted.length = 0;
    const ready = new Promise<void>((resolve, reject) => {
      readyListener = (event) => {
        const message = event.data;
        if (typeof message === "object" && message !== null && (message as Record<string, unknown>).type === "ready") resolve();
      };
      ownerBusinessPort.addEventListener("message", readyListener);
      ownerBusinessPort.start();
      readyTimer = setTimeout(() => reject(new Error("等待 Worker ready 消息超时")), 1000);
    });
    release();
    await ready;
    if (readyTimer !== undefined) clearTimeout(readyTimer);
    if (readyListener !== undefined) ownerBusinessPort.removeEventListener("message", readyListener);
    assert.deepEqual(posted, [{ type: "ready" }]);
    await send({ type: "create", seed: 1n });
    for (let count = 0; count < 8; count++) await new Promise((resolve) => setImmediate(resolve));
    assert.deepEqual(created, [setup]);
  } finally { if (readyTimer !== undefined) clearTimeout(readyTimer); if (readyListener !== undefined) (transport.channels[0]!.port1 as unknown as MessagePort).removeEventListener("message", readyListener); release(); transport.close(); hooks.deregister(); for (const [name, descriptor] of saved) { if (descriptor === undefined) Reflect.deleteProperty(globalThis, name); else Object.defineProperty(globalThis, name, descriptor); } }
});
