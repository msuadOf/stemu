import assert from "node:assert/strict";
import { mkdtemp, mkdir, readFile, rm, writeFile } from "node:fs/promises";
import { createHash } from "node:crypto";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import * as wasmCapability from "./wasm-package-capability.mjs";
import {
  WASM_PACKAGE_METADATA_FILENAMES,
  parseWasmPackageMetadata,
  produceWasmPackageMetadata,
  captureWasmBuildSourceIdentity,
  resolveWasmBuildConfig,
} from "./wasm-package-capability.mjs";

const hash = (value) => createHash("sha256").update(value).digest("hex");
const required = ["restore_json", "facade_slot_init_for_restore_json", "restore_prepared", "clear_prepared_restore", "commit_session_replacement", "prepare_session_replacement", "fence_session_replacement", "market_publisher_bind", "market_publisher_hold", "market_publisher_start", "market_publisher_flushed", "market_archive_attach", "market_archive_detach", "market_archive_latest", "market_archive_cold", "market_archive_receipt", "market_archive_failed", "market_archive_finish", "market_archive_tombstone", "market_archive_bind_tombstone", "market_archive_signal", "market_archive_take", "market_archive_write_result", "market_archive_release", "world_runtime_abi_version", "init_wasm_wait", "wasm_wait_abort_layout", "shutdown_session", "start_wasm_reclaimer", "close_wasm_reclaimer", "wasm_tombstone_bind_ingress", "wasm_tombstone_bind_publisher", "market_publisher_signal", "market_publisher_take", "market_publisher_resume", "market_publisher_ack", "market_publisher_release", "market_runner_enable", "market_runner_set_running", "market_runner_set_speed", "market_runner_set_pause", "market_runner_turn", "market_runner_speed_metrics", "market_runner_step_once", "market_runner_end_civil", "market_runner_observer_baseline", "market_runner_flush_runtime_sync", "market_runner_control_signal", "market_runner_command_consumed", "wasm_tombstone_init_primary", "wasm_wait_death_layout"];
const wasm = Buffer.from([0, 97, 115, 109, 1, 0, 0, 0]);
const glue = Buffer.from("export function restore_json() {}\n");
function bytesFor(provenance = {}) {
  const value = { kind: "wasm-build-provenance", sourceSha256: "a".repeat(64), wasmSha256: "b".repeat(64), glueSha256: "c".repeat(64), profile: "release", toolchain: "nightly-2026-09-05", buildConfig: { panic: "unwind", wasmPackNoOpt: null }, ...provenance };
  const raw = Buffer.from(`${JSON.stringify(value, null, 2)}\n`);
  const capability = { kind: "verified-package", wasmSha256: value.wasmSha256, glueSha256: value.glueSha256, sourceSha256: value.sourceSha256, buildManifestSha256: hash(raw), exports: [...required].sort() };
  return [raw, Buffer.from(`${JSON.stringify(capability, null, 2)}\n`)];
}

test("显式 command.env 配置优先于 environment，并保留 null", { timeout: 10000 }, () => {
  assert.deepEqual(resolveWasmBuildConfig({ env: { LIBOS_WASM_PANIC: "unwind", WASM_PACK_NO_OPT: null } }, {
    LIBOS_WASM_PANIC: "abort", WASM_PACK_NO_OPT: "1",
  }), { panic: "unwind", wasmPackNoOpt: null });
  assert.deepEqual(resolveWasmBuildConfig({ env: { LIBOS_WASM_PANIC: "abort", WASM_PACK_NO_OPT: "1" } }, {
    LIBOS_WASM_PANIC: "unwind", WASM_PACK_NO_OPT: null,
  }), { panic: "abort", wasmPackNoOpt: "1" });
  assert.deepEqual(resolveWasmBuildConfig({ env: {} }, { LIBOS_WASM_PANIC: "abort", WASM_PACK_NO_OPT: "1" }), {
    panic: "abort", wasmPackNoOpt: "1",
  });
  assert.throws(() => resolveWasmBuildConfig({ env: { LIBOS_WASM_PANIC: null, WASM_PACK_NO_OPT: null } }, {
    LIBOS_WASM_PANIC: "abort", WASM_PACK_NO_OPT: "1",
  }), /LIBOS_WASM_PANIC must be abort or unwind/);
});

test("metadata parser enforces the exact buildConfig cross-file identity contract", { timeout: 10000 }, () => {
  const [provenance, capability] = bytesFor();
  assert.deepEqual(parseWasmPackageMetadata(provenance, capability).provenance.buildConfig, { panic: "unwind", wasmPackNoOpt: null });
  const wrong = bytesFor({ profile: "dev" });
  assert.throws(() => parseWasmPackageMetadata(...wrong), /schema or build identity/);
  for (const buildConfig of [undefined, { panic: "abort" }, { panic: "unwind", wasmPackNoOpt: null, extra: true }, { panic: "other", wasmPackNoOpt: null }, { panic: "unwind", wasmPackNoOpt: 1 }]) {
    const invalid = JSON.parse(provenance);
    if (buildConfig === undefined) delete invalid.buildConfig;
    else invalid.buildConfig = buildConfig;
    assert.throws(() => parseWasmPackageMetadata(Buffer.from(JSON.stringify(invalid)), capability), /schema or build identity/);
  }
  const extra = Buffer.from(`${JSON.stringify({ ...JSON.parse(provenance), extra: true })}\n`);
  assert.throws(() => parseWasmPackageMetadata(extra, capability), /schema or build identity/);
  const driftValue = JSON.parse(capability);
  driftValue.exports = ["restore_json"];
  const drift = Buffer.from(`${JSON.stringify(driftValue, null, 2)}\n`);
  assert.throws(() => parseWasmPackageMetadata(provenance, drift), /missing required public functions/);
});

test("source identity is deterministic over the declared Rust compiler input closure", { timeout: 10000 }, async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "wasm-source-id-"));
  try {
    for (const relative of ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".cargo/config.toml", "apps/web-wasm/Cargo.toml", "apps/web-wasm/.cargo/config.toml", "apps/web-wasm/src/lib.rs", "packages/engine/Cargo.toml", "packages/engine/src/lib.rs", "packages/libos/Cargo.toml", "packages/libos/src/lib.rs"]) {
      const filename = path.join(root, relative);
      await mkdir(path.dirname(filename), { recursive: true });
      await writeFile(filename, relative);
    }
    const first = await captureWasmBuildSourceIdentity(root);
    const second = await captureWasmBuildSourceIdentity(root);
    assert.deepEqual(first, second);
    assert.deepEqual(first.map(({ path: item }) => item), first.map(({ path: item }) => item).sort());
    const libosSource = "packages/libos/src/lib.rs";
    assert.ok(first.some(({ path: item }) => item === "packages/libos/Cargo.toml"));
    assert.ok(first.some(({ path: item }) => item === libosSource));
    await writeFile(path.join(root, libosSource), "// changed LibOS source\n");
    await assert.rejects(produceWasmPackageMetadata({
      root,
      outDir: root,
      command: { command: "wasm-pack", args: ["build", "--release"], env: { RUSTUP_TOOLCHAIN: "nightly-2026-09-05" } },
      sourceSnapshot: first,
    }), /Rust source closure changed during wasm-pack build/);
  } finally { await rm(root, { recursive: true, force: true }); }
});

test("producer refuses non-pinned or non-release command identities", { timeout: 10000 }, async () => {
  await assert.rejects(produceWasmPackageMetadata({ root: path.resolve("."), outDir: path.resolve("."), command: { command: "wasm-pack", args: ["build", "--release"], env: {} }, sourceSnapshot: [{ path: "Cargo.lock", sha256: "a".repeat(64) }] }), /pin RUSTUP_TOOLCHAIN/);
  await assert.rejects(produceWasmPackageMetadata({ root: path.resolve("."), outDir: path.resolve("."), command: { command: "wasm-pack", args: ["build", "--release", "--no-default-features"], env: { RUSTUP_TOOLCHAIN: "nightly-2026-09-05" } }, sourceSnapshot: [{ path: "Cargo.lock", sha256: "a".repeat(64) }] }), /release builds with default features/);
});

test("metadata filenames stay the two published BASE-root assets", { timeout: 10000 }, () => {
  assert.deepEqual(WASM_PACKAGE_METADATA_FILENAMES, ["wasm-build-provenance.json", "verified-restore-capability.json"]);
  assert.notDeepEqual(wasm, glue);
});


for (const featureArgs of [["--features", "simulation-diagnostics"], ["--features=simulation-diagnostics"], ["-F", "simulation-diagnostics"], ["-Fsimulation-diagnostics"], ["-F=simulation-diagnostics"], ["--no-default-features"], ["--all-features"]]) {
  test(`直接 producer 拒绝显式 feature 参数 ${featureArgs.join(" ")}`, { timeout: 10000 }, async () => {
    await assert.rejects(produceWasmPackageMetadata({ root: path.resolve("."), outDir: path.resolve("."), command: { command: "wasm-pack", args: ["build", "--release", ...featureArgs], env: { RUSTUP_TOOLCHAIN: "nightly-2026-09-05" } }, sourceSnapshot: [{ path: "Cargo.lock", sha256: "a".repeat(64) }] }), /release builds with default features/);
  });
}


test("缺少共享 replacement ABI 的旧产物必须被拒绝", { timeout: 10000 }, () => {
  const [provenance, bytes] = bytesFor();
  const capability = JSON.parse(bytes);
  capability.exports = capability.exports.filter((name) => name !== "commit_session_replacement");
  assert.throws(() => parseWasmPackageMetadata(provenance, Buffer.from(JSON.stringify(capability))), /missing required public functions/);
});

test("缺少 authority flush 新导出的旧产物必须被拒绝", { timeout: 10000 }, () => {
  const [provenance, bytes] = bytesFor();
  const capability = JSON.parse(bytes);
  capability.exports = capability.exports.filter((name) => name !== "market_runner_flush_runtime_sync");
  assert.throws(() => parseWasmPackageMetadata(provenance, Buffer.from(JSON.stringify(capability))), /missing required public functions/);
});

async function reusableFixture() {
  const root = await mkdtemp(path.join(os.tmpdir(), "wasm-package-reuse-"));
  const outDir = path.join(root, "pkg");
  for (const relative of ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".cargo/config.toml", "apps/web-wasm/Cargo.toml", "apps/web-wasm/.cargo/config.toml", "apps/web-wasm/src/lib.rs", "packages/engine/Cargo.toml", "packages/engine/src/lib.rs", "packages/libos/Cargo.toml", "packages/libos/src/lib.rs", "LICENSE"]) {
    const filename = path.join(root, relative);
    await mkdir(path.dirname(filename), { recursive: true });
    const content = relative === "Cargo.toml" ? '[workspace.package]\nversion = "0.1.0"\n'
      : relative === "apps/web-wasm/Cargo.toml" ? '[package]\nname = "web-wasm"\nversion.workspace = true\n'
        : relative;
    await writeFile(filename, content);
  }
  await mkdir(outDir, { recursive: true });
  const names = [...required].sort();
  const uleb = (value) => { const bytes = []; do { let byte = value & 0x7f; value >>>= 7; if (value !== 0) byte |= 0x80; bytes.push(byte); } while (value !== 0); return bytes; };
  const section = (id, payload) => [id, ...uleb(payload.length), ...payload];
  const type = section(1, [1, 0x60, 0, 0]);
  const functions = section(3, [names.length, ...names.map(() => 0)]);
  const exports = section(7, [names.length, ...names.flatMap((name, index) => [...uleb(Buffer.byteLength(name)), ...Buffer.from(name), 0, index])]);
  const code = section(10, [names.length, ...names.flatMap(() => [2, 0, 0x0b])]);
  const wasm = Buffer.from([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0, ...type, ...functions, ...exports, ...code]);
  const glue = Buffer.from(`export function ${names.join("() {}\nexport function ")}() {}\n`);
  await writeFile(path.join(outDir, "web_wasm_bg.wasm"), wasm);
  await writeFile(path.join(outDir, "web_wasm.js"), glue);
  await writeFile(path.join(outDir, "LICENSE"), await readFile(path.join(root, "LICENSE")));
  const packageJson = { name: "web-wasm", version: "0.1.0", type: "module", main: "web_wasm.js", types: "web_wasm.d.ts", files: ["web_wasm_bg.wasm", "web_wasm.js", "web_wasm.d.ts"] };
  const declarations = names.map((name) => `export function ${name}(): void;`).join("\n");
  await writeFile(path.join(outDir, "package.json"), `${JSON.stringify(packageJson, null, 2)}\n`);
  await writeFile(path.join(outDir, "web_wasm.d.ts"), `${declarations}\n`);
  await writeFile(path.join(outDir, "web_wasm_bg.wasm.d.ts"), `${declarations}\n`);
  const command = { command: "wasm-pack", args: ["build", "apps/web-wasm", "--release"], env: { RUSTUP_TOOLCHAIN: "nightly-2026-09-05" } };
  await produceWasmPackageMetadata({ root, outDir, command, sourceSnapshot: await captureWasmBuildSourceIdentity(root) });
  return { root, outDir, command, wasm, glue, packageJson, declarations };
}

async function verifyFixture(f, extra = {}) {
  return wasmCapability.verifyReusableWasmPackage({ root: f.root, outDir: f.outDir, command: f.command, ...extra });
}

test("完全匹配的现有 WASM 包可复用，非目标构建不启用", { timeout: 10000 }, async () => {
  const f = await reusableFixture();
  try {
    assert.deepEqual(await verifyFixture(f), { reused: true });
    assert.equal((await verifyFixture(f, { command: { ...f.command, args: [...f.command.args, "--no-default-features"] } })).reused, false);
    assert.equal((await verifyFixture(f, { command: { ...f.command, env: {} } })).reused, false);
    const provenance = JSON.parse(await readFile(path.join(f.outDir, WASM_PACKAGE_METADATA_FILENAMES[0])));
    assert.deepEqual(provenance.buildConfig, { panic: "unwind", wasmPackNoOpt: null });
  } finally { await rm(f.root, { recursive: true, force: true }); }
});

test("复用校验绑定 command 与 environment 的实际构建配置", { timeout: 10000 }, async () => {
  const f = await reusableFixture();
  try {
    assert.equal((await verifyFixture(f, { environment: { LIBOS_WASM_PANIC: "abort" } })).reused, false);
    assert.equal((await verifyFixture(f, { environment: { WASM_PACK_NO_OPT: "1" } })).reused, false);
    assert.equal((await verifyFixture(f, { environment: { LIBOS_WASM_PANIC: "unwind", WASM_PACK_NO_OPT: null } })).reused, true);
  } finally { await rm(f.root, { recursive: true, force: true }); }
});

test("producer 显式记录 command.env 的 panic 与 no-opt 配置", { timeout: 10000 }, async () => {
  const f = await reusableFixture();
  try {
    for (const name of WASM_PACKAGE_METADATA_FILENAMES) await rm(path.join(f.outDir, name));
    f.command.env.LIBOS_WASM_PANIC = "abort";
    f.command.env.WASM_PACK_NO_OPT = "1";
    await produceWasmPackageMetadata({ root: f.root, outDir: f.outDir, command: f.command, sourceSnapshot: await captureWasmBuildSourceIdentity(f.root) });
    const provenance = JSON.parse(await readFile(path.join(f.outDir, WASM_PACKAGE_METADATA_FILENAMES[0])));
    assert.deepEqual(provenance.buildConfig, { panic: "abort", wasmPackNoOpt: "1" });
    assert.deepEqual(await verifyFixture(f), { reused: true });
  } finally { await rm(f.root, { recursive: true, force: true }); }
});

for (const mutation of ["source", "toolchain", "wasm", "glue", "exports", "license", "package-missing", "package-json", "package-name", "package-version", "package-type", "package-main", "package-types", "package-files", "types-missing", "types-empty", "types-parse", "types-export", "bg-types-missing", "bg-types-empty", "bg-types-parse", "bg-types-export", "panic", "no-opt"]) {
  test(`WASM 包 ${mutation} 漂移时明确返回未命中`, { timeout: 10000 }, async () => {
    const f = await reusableFixture();
    try {
      if (mutation === "source") await writeFile(path.join(f.root, "packages/libos/src/lib.rs"), "// drift\n");
      if (mutation === "toolchain") f.command.env.RUSTUP_TOOLCHAIN = "stable";
      if (mutation === "wasm") await writeFile(path.join(f.outDir, "web_wasm_bg.wasm"), Buffer.concat([f.wasm, Buffer.from([0])]));
      if (mutation === "glue") await writeFile(path.join(f.outDir, "web_wasm.js"), `${f.glue}\nexport function extra_public() {}\n`);
      if (mutation === "exports") {
        const changedGlue = Buffer.from(f.glue.toString("utf8").replace("export function restore_json() {}\n", ""));
        const provenanceName = WASM_PACKAGE_METADATA_FILENAMES[0];
        const provenanceBytes = Buffer.from(`${JSON.stringify({ ...JSON.parse(await readFile(path.join(f.outDir, provenanceName))), glueSha256: hash(changedGlue) }, null, 2)}\n`);
        const capability = JSON.parse(await readFile(path.join(f.outDir, WASM_PACKAGE_METADATA_FILENAMES[1])));
        capability.glueSha256 = hash(changedGlue);
        capability.buildManifestSha256 = hash(provenanceBytes);
        await writeFile(path.join(f.outDir, "web_wasm.js"), changedGlue);
        await writeFile(path.join(f.outDir, provenanceName), provenanceBytes);
        await writeFile(path.join(f.outDir, WASM_PACKAGE_METADATA_FILENAMES[1]), `${JSON.stringify(capability, null, 2)}\n`);
      }
      if (mutation === "license") await writeFile(path.join(f.outDir, "LICENSE"), "drift");
      if (mutation === "package-missing") await rm(path.join(f.outDir, "package.json"));
      if (mutation === "package-json") await writeFile(path.join(f.outDir, "package.json"), "{");
      if (["package-name", "package-version", "package-type", "package-main", "package-types", "package-files"].includes(mutation)) {
        const changed = { ...f.packageJson };
        if (mutation === "package-name") changed.name = "other";
        if (mutation === "package-version") changed.version = "9.9.9";
        if (mutation === "package-type") changed.type = "commonjs";
        if (mutation === "package-main") changed.main = "other.js";
        if (mutation === "package-types") changed.types = "other.d.ts";
        if (mutation === "package-files") changed.files = ["web_wasm.js"];
        await writeFile(path.join(f.outDir, "package.json"), JSON.stringify(changed));
      }
      if (["types-missing", "types-empty", "types-parse", "types-export"].includes(mutation)) {
        const filename = path.join(f.outDir, "web_wasm.d.ts");
        if (mutation === "types-missing") await rm(filename);
        if (mutation === "types-empty") await writeFile(filename, "");
        if (mutation === "types-parse") await writeFile(filename, "export function broken( {\n");
        if (mutation === "types-export") await writeFile(filename, f.declarations.replace("export function restore_json(): void;", "function restore_json(): void;"));
      }
      if (["bg-types-missing", "bg-types-empty", "bg-types-parse", "bg-types-export"].includes(mutation)) {
        const filename = path.join(f.outDir, "web_wasm_bg.wasm.d.ts");
        if (mutation === "bg-types-missing") await rm(filename);
        if (mutation === "bg-types-empty") await writeFile(filename, "");
        if (mutation === "bg-types-parse") await writeFile(filename, "export const broken = ;\n");
        if (mutation === "bg-types-export") await writeFile(filename, f.declarations.replace("export function restore_json(): void;", "function restore_json(): void;"));
      }
      if (mutation === "panic") f.command.env.LIBOS_WASM_PANIC = "abort";
      if (mutation === "no-opt") f.command.env.WASM_PACK_NO_OPT = "1";
      const result = await verifyFixture(f);
      assert.equal(result.reused, false);
      assert.equal(typeof result.reason, "string");
      assert.ok(result.reason.length > 0);
    } finally { await rm(f.root, { recursive: true, force: true }); }
  });
}

test("WASM 包缺失返回未命中，真正 I/O 错误仍抛出", { timeout: 10000 }, async () => {
  const f = await reusableFixture();
  try {
    await rm(path.join(f.outDir, "web_wasm_bg.wasm"));
    assert.equal((await verifyFixture(f)).reused, false);
    await writeFile(path.join(f.outDir, "web_wasm_bg.wasm"), f.wasm);
    if (process.platform !== "win32") {
      const directory = path.join(f.root, "unreadable");
      await mkdir(directory);
      await writeFile(path.join(directory, "blocked"), "x");
      const { chmod } = await import("node:fs/promises");
      await chmod(directory, 0o000);
      try {
        await assert.rejects(verifyFixture(f, { outDir: path.join(directory, "missing", "pkg") }), { code: "EACCES" });
      } finally { await chmod(directory, 0o700); }
    }
  } finally { await rm(f.root, { recursive: true, force: true }); }
});
