import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { describe, it } from "vitest";
import { createSessionStartup } from "./session-startup.ts";
import { readDesktopStartupSave } from "./startup-save-storage.ts";

describe("Tauri host startup contract", () => {
  it("awaits a ready Tauri host before App configures speed and reads snapshot", () => {
    const appSource = readFileSync(new URL("../app/useSessionHostLifecycle.ts", import.meta.url), "utf8");
    const startupSource = readFileSync(new URL("./session-startup.ts", import.meta.url), "utf8");
    const hostSource = readFileSync(new URL("./tauri-host.ts", import.meta.url), "utf8");
    const timelineSource = readFileSync(new URL("./tauri-timeline-state.ts", import.meta.url), "utf8");
    const updateSource = readFileSync(new URL("./host-update.ts", import.meta.url), "utf8");

    const adapterSource = readFileSync(new URL("./session-host-adapter.ts", import.meta.url), "utf8");
    const { startupArchiveReader } = createSessionStartup(false);
    assert.equal(startupArchiveReader({ kind: "tauri" }), readDesktopStartupSave);
    assert.equal(startupArchiveReader({ kind: "wasm" }), undefined);
    assert.equal(startupArchiveReader({ kind: "remote", baseUrl: "http://localhost" }), undefined);
    assert.match(appSource, /hostSession: options\.platform\.createHostSession\(startupTarget\)/);
    assert.match(startupSource, /return createSessionHostAdapter\(\{/);
    assert.match(adapterSource, /return options.createHost\(setup, seed, target, onSpawnFailure, archive, ticket, onProgress\);/);
    assert.match(appSource, /const onSpawnFailure = \(failure: HostFailure\) => \{ if \(!cancelled\) ports\.onSpawnFailure\(failure\); \};/);
    assert.match(adapterSource, /loadArchive: target.kind === "wasm" \? undefined : \(host, archive\) => host.load\(archive\)/);
    assert.match(startupSource, /if \(startupTarget\.kind === "tauri"\) return createTauriHost\(setup, seed\);/);
    assert.match(startupSource, /if \(startupTarget\.kind === "remote"\) \{\s*if \(startupTarget\.market === undefined\) throw new Error\([^)]+\);\s*return attachRemoteHost\(startupTarget\.baseUrl, startupTarget\.market\.token, startupTarget\.market\.context\);/);
    assert.match(startupSource, /const options = \{ enableE2EStepping: tradingE2EMode, onSpawnFailure, initialArchive, memoryAdmissionTicket, onInitializationProgress, \.\.\.wasmRuntimeOptions \};/);
    const hostReadyIndex = appSource.indexOf("host = await hostSession.createHost({ setup, seed, archive: initialSlot }, onSpawnFailure, onInitializationProgress);");
    const conditionalLoadIndex = appSource.indexOf("if (initialSlot !== null && hostSession.loadArchive !== undefined) await hostSession.loadArchive(host, initialSlot);");
    const appWiringIndex = appSource.indexOf("hostRef.current = host;", hostReadyIndex);
    assert.notEqual(hostReadyIndex, -1);
    assert.ok(conditionalLoadIndex > hostReadyIndex);
    assert.ok(appWiringIndex > conditionalLoadIndex);
    assert.match(hostSource, /export async function createTauriHost/);
    assert.match(hostSource, /await invokeBaseline\("engine_baseline", \{ sessionId, generation: timeline\.currentGeneration\(\) \}\)/);
    assert.match(hostSource, /timeline\.installInitialBaseline\(initialBaseline\)/);
    assert.match(timelineSource, /response\.generation !== this\.generation/);
    assert.match(timelineSource, /return this\.installSnapshot\(response, "Tauri engine_baseline"\)/);
    assert.match(timelineSource, /prepareBaselineUpdate\(response\.generation, response\.snapshot, response\.stock_catalog, response\.company_catalog, \{\s*civilDate: parseIsoDate\(response\.civil_date, `\$\{where\}\.civil_date`\), revision: null,\s*\}, \[\], \[\], response\.working_orders, response\.latest_checkpoint\)/);
    assert.match(updateSource, /parseProtocolSnapshot\(snapshot, "baseline\.snapshot", resolver\)/);
    assert.match(timelineSource, /parseIsoDate\(response\.civil_date, `\$\{where\}\.civil_date`\)/);
  });

  it("uses an explicit JSON-safe protocol for the fastest desktop speed", () => {
    const hostSource = readFileSync(new URL("./tauri-host.ts", import.meta.url), "utf8");
    assert.match(hostSource, /multiplier === Infinity \? "Fastest"/);
  });

  it("uses the same speed metrics contract as the other engine hosts", () => {
    const hostSource = readFileSync(new URL("./tauri-host.ts", import.meta.url), "utf8");
    assert.match(hostSource, /invoke<unknown>\("speed_metrics"/);
    assert.match(hostSource, /return parseSpeedMetrics/);
  });

  it("uses generated report DTOs and generation-tagged query and restore IPC", () => {
    const hostSource = readFileSync(new URL("./tauri-host.ts", import.meta.url), "utf8");
    assert.match(hostSource, /publicCompanyReports: true/);
    assert.match(hostSource, /invoke<unknown>\("public_reports"/);
    assert.match(hostSource, /invoke<unknown>\("public_report_by_id"/);
    assert.match(hostSource, /generation: timeline\.currentGeneration\(\)/);
  });

  it("keeps generation as an exact decimal string and preserves actor restore ordering", () => {
    const hostSource = readFileSync(new URL("./tauri-host.ts", import.meta.url), "utf8");
    const timelineSource = readFileSync(new URL("./tauri-timeline-state.ts", import.meta.url), "utf8");
    const actorSource = readFileSync(
      new URL("../../../desktop/src-tauri/src/actor.rs", import.meta.url),
      "utf8",
    );
    const libSource = readFileSync(
      new URL("../../../desktop/src-tauri/src/lib.rs", import.meta.url),
      "utf8",
    );

    assert.match(timelineSource, /private generation = "1"/);
    assert.match(timelineSource, /BigInt\(value\) \+ 1n/);
    assert.doesNotMatch(hostSource + timelineSource, /Number\((?:currentGeneration|this\.generation)\)/);
    assert.match(libSource, /byte\.is_ascii_digit\(\)/);
    // Match the method's closing brace at the same indentation as its signature.
    const restore = /^    async fn restore\([^{]*\{([\s\S]*?)^    \}\r?$/m.exec(actorSource)?.[1];
    assert.ok(restore, "expected the actor restore body");
    const steps = [
      "let restored = ProtocolSession::restore(&slot)?;",
      "ReplacementPlan::prepare(self.generation)?;",
      "let next_generation = replacement_plan.generation();",
      ".install(next_generation, next_epoch);",
      ".commit(&mut self.game, &mut self.generation, restored)",
      "self.delivery.replace(",
    ];
    let previous = -1;
    for (const step of steps) {
      const index = restore.indexOf(step);
      assert.ok(index > previous, `missing or out of order in actor restore: ${step}`);
      previous = index;
    }
    assert.match(actorSource, /EngineUpdate::CivilUpdate/);
  });

  it("pauses a host that finishes initialization after the page became hidden", () => {
    const appSource = readFileSync(new URL("../app/useSessionHostLifecycle.ts", import.meta.url), "utf8");
    const startupSource = readFileSync(new URL("./session-startup.ts", import.meta.url), "utf8");
    const startIndex = appSource.indexOf("await host.start(");
    const hiddenStopIndex = appSource.indexOf("if (sharedMarket === undefined && isDocumentHidden()) await host.stop();", startIndex);

    assert.notEqual(startIndex, -1);
    assert.notEqual(hiddenStopIndex, -1);
    assert.ok(hiddenStopIndex > startIndex);
    assert.match(startupSource, /isDocumentHidden: \(\) => document\.hidden/);
  });
});
