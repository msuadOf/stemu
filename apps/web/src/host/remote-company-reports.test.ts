import { catalogWireFixture } from "./catalog-test-fixture.ts";
import assert from "node:assert/strict";
import { test } from "vitest";
import type { PublicReportSummary, SessionSetup } from "../types/engine.ts";
import { publicReportGold } from "../components/company/public-report-fixture.ts";
import { createRemoteHost } from "./remote-host.ts";
import { mirrorOrigin } from "./protocol-test-fixtures.ts";

function reportFixture(): PublicReportSummary {
  return publicReportGold();
}

function json(value: unknown): Response {
  return new Response(JSON.stringify(value), { headers: { "content-type": "application/json" } });
}

async function remoteFixture(respond: (request: number) => Response | Promise<Response>, token?: string) {
  const requests: { url: URL; init: RequestInit | undefined }[] = [];
  const host = await createRemoteHost({} as SessionSetup, 1n, {
    baseUrl: "https://reports.example",
    token,
    fetchFn: async (input, init) => {
      const url = new URL(input instanceof Request ? input.url : String(input));
      if (url.pathname === "/api/new") return json({ session_id: "session /?&", session_token: "session-token" });
      if (url.pathname === "/api/host-capabilities") return json({ npcDecisionDiagnostics: false });
      requests.push({ url, init });
      return respond(requests.length);
    },
    webSocketFactory: () => { throw new Error("report queries must not open a WebSocket"); },
  });
  assert.ok(host.queryPublicReports);
  assert.ok(host.publicReportById);
  return {
    host, requests,
    query: host.queryPublicReports.bind(host),
    byId: host.publicReportById.bind(host),
  };
}

test("remote report ownership cannot survive a restored timeline with reused IDs", async () => {
  const old = reportFixture();
  const replacement = { ...old, company_id: 4 };
  let restored = false;
  const socket = {
    readyState: 1,
    onmessage: null as ((event: MessageEvent) => void) | null,
    onerror: null,
    onclose: null,
    close() {},
    send() {
      queueMicrotask(() => socket.onmessage?.({ data: JSON.stringify({ Baseline: { ...catalogWireFixture({ seq: 0, tick: 0, day: 0, phase: "Continuous", mirror_origin: mirrorOrigin(0), markets: {}, accounts: {}, daily_candles: {}, active_daily_candles: {} }),
        timeline_generation: restored ? 2 : 1,
        snapshot: { seq: 0, tick: 0, day: 0, phase: "Continuous", mirror_origin: mirrorOrigin(0), markets: {}, accounts: {}, daily_candles: {}, active_daily_candles: {} },
        civil_date: "2030-01-02", public_revision: 0, public_report_ids: [],
      } }) } as MessageEvent));
    },
  };
  const host = await createRemoteHost({} as SessionSetup, 1n, {
    baseUrl: "https://reports.example",
    webSocketFactory: () => socket as unknown as WebSocket,
    fetchFn: async (input) => {
      const url = new URL(String(input));
      if (url.pathname === "/api/new") return json({ session_id: "session", session_token: "token" });
      if (url.pathname === "/api/host-capabilities") return json({ npcDecisionDiagnostics: false });
      if (url.pathname === "/api/load") { restored = true; return json({}); }
      if (url.pathname.endsWith(`/reports/${old.id}`)) return json(restored ? replacement : old);
      return json({ reports: [restored ? replacement : old], next_cursor: null });
    },
  });
  host.start(() => {});
  await host.queryPublicReports!({ company_id: old.company_id, cursor: null, page_size: null });
  await host.load({});
  await assert.rejects(host.publicReportById!(old.id), /公司.*先查询/);
  const page = await host.queryPublicReports!({ company_id: replacement.company_id, cursor: null, page_size: null });
  assert.deepEqual(page.reports, [replacement]);
  assert.deepEqual(await host.publicReportById!(old.id), replacement);
});

test("remote advertises its public company report capability", async () => {
  const { host } = await remoteFixture(() => json({ reports: [], next_cursor: null }));
  assert.equal(host.capabilities.publicCompanyReports, true);
});

test("remote page uses the company route, opaque cursor, server limit and owning token", async () => {
  const report = { ...reportFixture(), id: "9007199254740993", company_id: 7 };
  // wire 游标是 PublicationId（u32）数值；不透明性由 by-ID 的十进制串 id 保留。
  const cursor = 4_294_967_295;
  const page = { reports: [report], next_cursor: report.id };
  const { query, requests } = await remoteFixture(() => json(page));
  assert.deepEqual(await query({ company_id: report.company_id, cursor, page_size: 1 }), page);
  assert.equal(requests.length, 1);
  assert.equal(requests[0]!.url.pathname, `/api/companies/${report.company_id}/reports`);
  assert.deepEqual([...requests[0]!.url.searchParams], [["session_id", "session /?&"], ["cursor", String(cursor)], ["limit", "1"]]);
  assert.equal(requests[0]!.init?.method, "GET");
  assert.equal(new Headers(requests[0]!.init?.headers).get("authorization"), "Bearer session-token");
});

test("remote omits null pagination rather than sending null or inventing limits", async () => {
  const page = { reports: [], next_cursor: null };
  const { query, requests } = await remoteFixture(() => json(page));
  assert.deepEqual(await query({ company_id: reportFixture().company_id, cursor: null, page_size: null }), page);
  assert.deepEqual([...requests[0]!.url.searchParams], [["session_id", "session /?&"]]);
});

test("remote by-ID refetches the report from its verified company route with the explicit token", async () => {
  const report = { ...reportFixture(), id: "9007199254740993" };
  const { query, byId, requests } = await remoteFixture((request) => json(request === 1 ? { reports: [report], next_cursor: null } : report), "explicit-token");
  await query({ company_id: report.company_id, cursor: null, page_size: null });
  assert.deepEqual(await byId(report.id), report);
  assert.equal(requests.length, 2);
  assert.equal(requests[1]!.url.pathname, `/api/companies/${report.company_id}/reports/${report.id}`);
  assert.deepEqual([...requests[1]!.url.searchParams], [["session_id", "session /?&"]]);
  assert.equal(requests[1]!.init?.method, "GET");
  for (const request of requests) assert.equal(new Headers(request.init?.headers).get("authorization"), "Bearer explicit-token");
});

test("remote rejects unknown report ownership without guessing a company or fetching", async () => {
  const { byId, requests } = await remoteFixture(() => { throw new Error("unknown reports must not be fetched"); });
  await assert.rejects(byId("123"), /123.*公司.*先查询/);
  assert.equal(requests.length, 0);
});

test("remote rejects cross-company pages atomically without registering their valid prefix", async () => {
  const report = reportFixture();
  const { query, byId, requests } = await remoteFixture(() => json({
    reports: [report, { ...report, id: "123", company_id: 5 }], next_cursor: null,
  }));
  await assert.rejects(query({ company_id: report.company_id, cursor: null, page_size: null }), /公司.*不匹配/);
  await assert.rejects(byId(report.id), /公司.*先查询/);
  assert.equal(requests.length, 1);
});

test("remote rejects conflicting report ownership without overwriting the verified company", async () => {
  const report = reportFixture();
  const { query, byId, requests } = await remoteFixture((request) => json(request === 1
    ? { reports: [report], next_cursor: null }
    : request === 2 ? { reports: [{ ...report, company_id: 5 }], next_cursor: null } : report));
  await query({ company_id: report.company_id, cursor: null, page_size: null });
  await assert.rejects(query({ company_id: 5, cursor: null, page_size: null }), /公司.*不匹配/);
  assert.deepEqual(await byId(report.id), report);
  assert.equal(requests[2]!.url.pathname, `/api/companies/${report.company_id}/reports/${report.id}`);
});

for (const changed of [{ company_id: 5 }, { id: "123" }]) {
  test(`remote rejects a by-ID response with mismatched ${Object.keys(changed)[0]}`, async () => {
    const report = reportFixture();
    const { query, byId } = await remoteFixture((request) => json(request === 1
      ? { reports: [report], next_cursor: null } : { ...report, ...changed }));
    await query({ company_id: report.company_id, cursor: null, page_size: null });
    await assert.rejects(byId(report.id), /报告.*不匹配/);
  });
}

for (const status of [403, 404, 500]) {
  test(`remote exposes HTTP ${status} for both report query entries without cached fallback`, async () => {
    const report = reportFixture();
    const { query, byId, requests } = await remoteFixture((request) => request === 1
      ? json({ reports: [report], next_cursor: null }) : new Response("REPORT_NOT_VISIBLE", { status }));
    await query({ company_id: report.company_id, cursor: null, page_size: null });
    await assert.rejects(byId(report.id), new RegExp(`HTTP ${status}.*REPORT_NOT_VISIBLE`));
    await assert.rejects(query({ company_id: report.company_id, cursor: null, page_size: null }), new RegExp(`HTTP ${status}.*REPORT_NOT_VISIBLE`));
    assert.equal(requests.length, 3);
  });
}

test("remote exposes network, JSON and DTO failures instead of returning empty reports", async () => {
  const report = reportFixture();
  const failures = [
    () => { throw new Error("network offline"); },
    () => new Response("not JSON"),
    () => json({ reports: [{ ...report, accounting: { ...report.accounting, total_assets: 1 } }], next_cursor: null }),
  ];
  for (const [index, failure] of failures.entries()) {
    const { query } = await remoteFixture(failure);
    await assert.rejects(query({ company_id: report.company_id, cursor: null, page_size: null }), [/network offline/, /不是合法 JSON/, /精确十进制字符串/][index]);
  }
});

for (const queryKind of ["page", "by-id"] as const) {
  test(`remote ${queryKind} response cannot cross a baseline timeline change`, { timeout: 10000 }, async () => {
    const report = reportFixture();
    let delayed = false;
    let finish: ((response: Response) => void) | null = null;
    const socket = { readyState: 1, close() {}, send() {}, onmessage: null, onerror: null, onclose: null } as unknown as WebSocket;
    const host = await createRemoteHost({} as SessionSetup, 1n, {
      baseUrl: "https://reports.example",
      webSocketFactory: () => socket,
      fetchFn: async (input) => {
        const path = new URL(String(input)).pathname;
        if (path === "/api/new") return json({ session_id: "session", session_token: "token" });
        if (path === "/api/host-capabilities") return json({ npcDecisionDiagnostics: false });
        if (path.includes("/reports")) {
          if (delayed) return new Promise<Response>((resolve) => { finish = resolve; });
          return json({ reports: [report], next_cursor: null });
        }
        return json({});
      },
    });
    const publishBaseline = (generation: number) => socket.onmessage!({ data: JSON.stringify({ Baseline: { ...catalogWireFixture({ seq: 0, tick: 0, day: 0, phase: "Continuous", mirror_origin: mirrorOrigin(0), markets: {}, accounts: {}, daily_candles: {}, active_daily_candles: {} }),
      timeline_generation: generation,
      snapshot: { seq: 0, tick: 0, day: 0, phase: "Continuous", mirror_origin: mirrorOrigin(0), markets: {}, accounts: {}, daily_candles: {}, active_daily_candles: {} },
      civil_date: "2030-01-02", public_revision: 0, public_report_ids: [],
    } }) } as MessageEvent);
    host.start(() => {});
    publishBaseline(1);
    const query = { company_id: report.company_id, cursor: null, page_size: null };
    await host.queryPublicReports!(query);
    publishBaseline(1);
    delayed = true;
    const pending = queryKind === "page" ? host.queryPublicReports!(query) : host.publicReportById!(report.id);
    const rejected = assert.rejects(pending, /时间线变更失效/);
    publishBaseline(2);
    finish!(json(queryKind === "page" ? { reports: [report], next_cursor: null } : report));
    await rejected;
    await assert.rejects(host.publicReportById!(report.id), /公司.*先查询/);
    delayed = false;
    assert.deepEqual((await host.queryPublicReports!(query)).reports, [report]);
    host.dispose();
  });
}
