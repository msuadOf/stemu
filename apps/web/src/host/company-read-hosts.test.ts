import assert from "node:assert/strict";
import { test } from "vitest";
import { mockIPC, clearMocks } from "@tauri-apps/api/mocks";
import { createTauriHost } from "./tauri-host.ts";
import { createRemoteHost } from "./remote-host.ts";
import { LegacyWorker, bootstrapLegacy, createLegacyHost, drainLegacyPorts } from "./worker-host-legacy.test-support.ts";
import { mirrorOrigin, market, dailyCandle } from "./protocol-test-fixtures.ts";
import type { EngineHost } from "./engine-host.ts";
import type { SessionSetup } from "../types/engine.ts";
import { readFileSync } from "node:fs";

const snapshot = { seq: 0, tick: 0, day: 0, phase: "Continuous", mirror_origin: mirrorOrigin(0), markets: { "0": market() }, accounts: {}, daily_candles: { "0": [] }, active_daily_candles: { "0": dailyCandle() } };
const stocks = [{ id: 0, code: "600101" }];
const companies = [{ id: 7, code: "实际发行人", name: "公司", listed_stock: 0 }];
const status = { mode: "AShareIndividual", identity: "Personal", stocks: [{ stock: "600101", status: "IndividualPublicMarket" }] };
const flat = { payment_id: "pay1", plan_id: "plan1", account: "0", paid_on: "2030-06-01", gross: "1000", rate_bp: 1000, withheld: "100" };
type Calls = { query: unknown; generation: unknown; account?: unknown }[];
type Answer = (kind: string) => unknown | Promise<unknown>;
const answer: Answer = kind => ({ owner: "0", value: { kind, data: kind === "AccountDividendTaxStatus" ? status : kind === "OwnerFlatWithholdingReceipts" ? [flat] : [] } });

async function withHost(kind: "Worker" | "Tauri" | "Remote", body: (host: EngineHost, calls: Calls, respond: (value: Answer) => void, replaceBaseline: () => Promise<void>) => Promise<void>, catalog = { stocks, companies }) {
  const calls: Calls = []; let response = answer;
  let host: EngineHost | undefined;
  let replaceBaseline: () => Promise<void> = async () => { throw new Error("基线 fixture 尚未初始化"); };
  const restore: (() => void)[] = [];
  try {
    if (kind === "Worker") {
      const original = Object.getOwnPropertyDescriptor(globalThis, "Worker");
      class QueryWorker extends LegacyWorker {
        static current: QueryWorker;
        constructor() { super(); QueryWorker.current = this; }
        postMessage(raw: Record<string, unknown>) {
          this.prepare(raw);
          if (raw.type !== "companyReadQuery") return;
          calls.push({ query: raw.query, generation: raw.generation, account: raw.account });
          const query = raw.query as { kind: string };
          void Promise.resolve(response(query.kind)).then(value => this.emit({ type: "companyReadQuery", requestId: raw.requestId, generation: raw.generation, result: value }));
        }
        terminate() {}
        emit(data: unknown) { this.dispatchEvent(Object.assign(new Event("message"), { data })); }
      }
      Object.defineProperty(globalThis, "Worker", { configurable: true, value: QueryWorker });
      restore.push(() => { if (original) Object.defineProperty(globalThis, "Worker", original); else Reflect.deleteProperty(globalThis, "Worker"); });
      const pending = createLegacyHost({} as SessionSetup, 1n);
      const engine = QueryWorker.current;
      await bootstrapLegacy(engine);
      engine.emit({ type: "baseline", generation: 1, snapshot, stockCatalog: catalog.stocks, companyCatalog: catalog.companies, civilDate: "2030-06-01" });
      host = await pending;
      replaceBaseline = async () => { engine.emit({ type: "baseline", generation: 1, snapshot, stockCatalog: catalog.stocks, companyCatalog: catalog.companies, civilDate: "2030-06-01" }); await drainLegacyPorts(); };
    } else if (kind === "Tauri") {
      const original = Object.getOwnPropertyDescriptor(globalThis, "window");
      Object.defineProperty(globalThis, "window", { configurable: true, value: { crypto: globalThis.crypto } });
      restore.push(() => { clearMocks(); if (original) Object.defineProperty(globalThis, "window", original); else Reflect.deleteProperty(globalThis, "window"); });
      mockIPC(async (command, input) => {
        if (command === "create_session") return "session-1";
        if (command === "host_capabilities") return { npcDecisionDiagnostics: false };
        if (command === "engine_baseline") return { generation: "1", timeline_id: "t1", snapshot, stock_catalog: catalog.stocks, company_catalog: catalog.companies, civil_date: "2030-06-01" };
        if (command === "company_read_query") {
          const args = input as Record<string, unknown>;
          calls.push({ query: args.query, generation: args.generation, account: args.account });
          return { generation: "1", ...await response((args.query as { kind: string }).kind) as Record<string, unknown> };
        }
        return null;
      }, { shouldMockEvents: true });
      host = await createTauriHost({} as SessionSetup, 1n);
      replaceBaseline = async () => host!.refreshBaseline();
    } else {
      const fetchFn = (async (input: string | URL | Request, init?: RequestInit) => {
        const url = String(input);
        if (url.endsWith("/api/new")) return new Response(JSON.stringify({ session_id: "session-1", session_token: "token-1" }));
        if (url.includes("/api/host-capabilities?")) return new Response(JSON.stringify({ npcDecisionDiagnostics: false }));
        if (url.endsWith("/api/company-read-query")) {
          assert.equal(init?.method, "POST");
          assert.ok(init);
          assert.equal(new Headers(init.headers).get("authorization"), "Bearer token-1");
          const args = JSON.parse(String(init?.body)) as Record<string, unknown>;
          calls.push({ query: args.query, generation: args.generation, account: args.account });
          return new Response(JSON.stringify({ generation: "1", ...await response((args.query as { kind: string }).kind) as Record<string, unknown> }));
        }
        return new Response(null);
      }) as typeof fetch;
      const socket = { readyState: 1, close() {}, send() {}, onmessage: null, onclose: null, onerror: null } as unknown as WebSocket;
      host = await createRemoteHost({} as SessionSetup, 1n, { baseUrl: "http://127.0.0.1:3000", fetchFn, webSocketFactory: () => socket });
      await host.start(() => undefined);
      socket.onmessage!({ data: JSON.stringify({ Baseline: { timeline_generation: 1, snapshot, stock_catalog: catalog.stocks, company_catalog: catalog.companies, civil_date: "2030-06-01", public_revision: 0, public_report_ids: [] } }) } as MessageEvent);
      replaceBaseline = async () => { socket.onmessage!({ data: JSON.stringify({ Baseline: { timeline_generation: 1, snapshot, stock_catalog: catalog.stocks, company_catalog: catalog.companies, civil_date: "2030-06-01", public_revision: 1, public_report_ids: [] } }) } as MessageEvent); };
    }
    await body(host, calls, next => { response = next; }, replaceBaseline);
  } finally {
    await host?.dispose();
    for (const reset of restore.reverse()) reset();
  }
}

for (const kind of ["Worker", "Tauri", "Remote"] as const) {
  test(`${kind} 真实 host 注册公司只读查询，发送同代请求且不能指定其他账户`, { timeout: 10_000 }, async () => {
    await withHost(kind, async (host, calls) => {
      assert.deepEqual(await host.queryAccountDividendTaxStatus!(), status);
      assert.deepEqual(await host.queryOwnerFlatWithholdingReceipts!(), [flat]);
      assert.deepEqual(calls.map(call => call.query), [{ kind: "AccountDividendTaxStatus" }, { kind: "OwnerFlatWithholdingReceipts" }]);
      assert.equal(calls.every(call => call.generation === (kind === "Worker" ? 1 : "1") && call.account === undefined), true);
    });
  });
  test(`${kind} 真实 host 拒绝其他账户回执与错 kind，不用空列表掩盖失败`, { timeout: 10_000 }, async () => {
    await withHost(kind, async (host, _calls, respond) => {
      respond(() => ({ owner: "0", value: { kind: "OwnerFlatWithholdingReceipts", data: [{ ...flat, account: "9" }] } }));
      await assert.rejects(host.queryOwnerFlatWithholdingReceipts!(), /account/);
      respond(() => ({ owner: "0", value: { kind: "AccountDividendTaxStatus", data: status } }));
      await assert.rejects(host.queryOwnerRightsOfferings!(), /kind/);
    });
  });
  test(`${kind} 真实 host 销毁后拒绝迟到的本人查询成功`, { timeout: 10_000 }, async () => {
    await withHost(kind, async (host, _calls, respond) => {
      let complete!: (value: unknown) => void;
      respond(() => new Promise(resolve => { complete = resolve; }));
      const pending = host.queryAccountDividendTaxStatus!();
      const rejected = assert.rejects(pending, /销毁|关闭|过期|generation|中断/);
      await host.dispose();
      complete({ owner: "0", value: { kind: "AccountDividendTaxStatus", data: status } });
      await rejected;
    });
  });
  if (kind !== "Remote") test(`${kind} 本地固定玩家零不能接受改写为其他 owner 的完整回执`, { timeout: 10_000 }, async () => {
    await withHost(kind, async (host, _calls, respond) => {
      respond(() => ({ owner: "9", value: { kind: "OwnerFlatWithholdingReceipts", data: [{ ...flat, account: "9" }] } }));
      await assert.rejects(host.queryOwnerFlatWithholdingReceipts!(), /owner/);
    });
  });
  test(`${kind} 同 generation 重装基线仍拒绝旧目录查询结果`, { timeout: 10_000 }, async () => {
    await withHost(kind, async (host, _calls, respond, replaceBaseline) => {
      let complete!: (value: unknown) => void;
      respond(() => new Promise(resolve => { complete = resolve; }));
      const pending = host.queryAccountDividendTaxStatus!();
      const rejected = assert.rejects(pending, /generation|过期/);
      await replaceBaseline();
      complete({ owner: "0", value: { kind: "AccountDividendTaxStatus", data: status } });
      await rejected;
    });
  });
}

test("Tauri 公司查询拒绝保留结构化失败的可见详情，不将对象显示成 object Object", { timeout: 10_000 }, async () => {
  await withHost("Tauri", async (host, _calls, respond) => {
    respond(() => { throw { kind: "Query", data: { kind: "UnknownCompany", data: { company: 7 } } }; });
    await assert.rejects(host.queryOwnerRightsOfferings!(), error => {
      assert.ok(error instanceof Error);
      assert.match(error.message, /Tauri.*公司查询/);
      assert.match(error.message, /UnknownCompany/);
      assert.doesNotMatch(error.message, /\[object Object\]/);
      return true;
    });
  });
});

type RustWireRow = { generation?: string; owner: string; value: { kind: string; data: unknown } };
function rustWire(name: string): RustWireRow[] {
  const bytes = readFileSync(new URL(`./fixtures/company-read/${name}`, import.meta.url));
  return JSON.parse(bytes.toString("utf8")) as RustWireRow[];
}
const actualRust = {
  Worker: rustWire("wire-engine.json"),
  Remote: rustWire("wire-server.json"),
  Tauri: rustWire("wire-tauri.json"),
};

for (const kind of ["Worker", "Tauri", "Remote"] as const) test(`${kind} 真实 Rust 六 kind 原始 JSON 通过现有 TypeScript host 与严格 decoder`, { timeout: 10_000 }, async () => {
  const rows = actualRust[kind];
  const byKind = new Map(rows.map(row => [row.value.kind, row]));
  assert.equal(byKind.size, 6);
  // 单股目录来自各 Rust fixture 的 setup 与 issuer_specs；这是受控 baseline，非 browser 取样。
  const code = kind === "Worker" ? "600888" : "600101";
  await withHost(kind, async (host, calls, respond) => {
    respond(queryKind => { const row = byKind.get(queryKind); assert.ok(row); return row; });
    assert.deepEqual(await host.queryAccountDividendTaxStatus!(), byKind.get("AccountDividendTaxStatus")!.value.data);
    assert.deepEqual(await host.queryCompanyCapabilities!(`C-${code}`), byKind.get("CompanyCapabilities")!.value.data);
    assert.deepEqual(await host.queryCompanyPeriodExplanation!(`C-${code}`, "2029-12-31"), byKind.get("CompanyPeriodExplanation")!.value.data);
    assert.deepEqual(await host.queryDividendTaxOutstandingViews!(), byKind.get("DividendTaxOutstandingViews")!.value.data);
    assert.deepEqual(await host.queryOwnerFlatWithholdingReceipts!(), byKind.get("OwnerFlatWithholdingReceipts")!.value.data);
    assert.deepEqual(await host.queryOwnerRightsOfferings!(), byKind.get("OwnerRightsOfferings")!.value.data);
    assert.equal(calls.length, 6);
    assert.deepEqual(calls[1].query, { kind: "CompanyCapabilities", data: { company: 0 } });
    assert.equal(calls.every(call => call.account === undefined), true);
  }, { stocks: [{ id: 0, code }], companies: [{ id: 0, code: `C-${code}`, name: "Rust fixture 公司", listed_stock: 0 }] });
});

test("Tauri 真实 IPC 领域拒绝保留 BusinessCondition 与尚未结算的具体原因", { timeout: 10_000 }, async () => {
  const bytes = readFileSync(new URL("./fixtures/company-read/wire-tauri-failures.json", import.meta.url));
  const [failure] = JSON.parse(bytes.toString("utf8")) as unknown[];
  await withHost("Tauri", async (host, _calls, respond) => {
    respond(() => { throw failure; });
    await assert.rejects(host.queryCompanyPeriodExplanation!("实际发行人", "2030-01-31"), error => {
      assert.ok(error instanceof Error);
      assert.match(error.message, /BusinessCondition/);
      assert.match(error.message, /2030-01-31.*尚未结算/);
      assert.doesNotMatch(error.message, /\[object Object\]/);
      return true;
    });
  });
});
