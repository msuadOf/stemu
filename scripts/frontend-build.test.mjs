import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdir, mkdtemp, readFile, readdir, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { verifyReusableWasmPackage, WASM_RESTORE_REQUIRED_EXPORTS } from "./wasm-package-capability.mjs";

const api = () => import("./frontend-build.mjs");

const hash = (bytes) => createHash("sha256").update(bytes).digest("hex");
const requiredExports = [...WASM_RESTORE_REQUIRED_EXPORTS];

async function sourceFixture(root) {
  const inputs = ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".cargo/config.toml", "apps/web-wasm/Cargo.toml", "apps/web-wasm/.cargo/config.toml", "apps/web-wasm/src/lib.rs", "packages/engine/Cargo.toml", "packages/engine/src/lib.rs", "packages/libos/Cargo.toml", "packages/libos/src/lib.rs"];
  const rows = [];
  for (const relative of inputs.sort()) {
    const bytes = relative === "apps/web-wasm/Cargo.toml"
      ? '[package]\nname = "web-wasm"\nversion = "0.1.0"\nlicense-file = "../../LICENSE"\nwasm-bindgen = "=0.2.122"\n'
      : relative === "Cargo.lock"
        ? 'version = 4\n\n[[package]]\nname = "wasm-bindgen"\nversion = "0.2.122"\n'
        : "// fixture\n";
    await mkdir(path.dirname(path.join(root, relative)), { recursive: true });
    await writeFile(path.join(root, relative), bytes);
    rows.push({ path: relative, sha256: hash(bytes) });
  }
  return rows;
}

function packageFixture(diagnostic = false, omit) {
  const names = (diagnostic ? [...requiredExports, "private_diagnostic"] : requiredExports).filter((name) => name !== omit);
  const uleb = (value) => { const bytes = []; do { let byte = value & 0x7f; value >>>= 7; if (value !== 0) byte |= 0x80; bytes.push(byte); } while (value !== 0); return bytes; };
  const section = (id, payload) => [id, ...uleb(payload.length), ...payload];
  const type = section(1, [1, 0x60, 0, 0]);
  const functions = section(3, [names.length, ...names.map(() => 0)]);
  const exports = section(7, [names.length, ...names.flatMap((name, index) => [...uleb(Buffer.byteLength(name)), ...Buffer.from(name), 0, index])]);
  const code = section(10, [names.length, ...names.flatMap(() => [2, 0, 0x0b])]);
  return { wasm: Buffer.from([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0, ...type, ...functions, ...exports, ...code]), glue: `// ${diagnostic ? "bad" : "fresh"} glue\nexport function ${names.join("() {}\nexport function ")}() {}\n` };
}

async function writePackageFixture(directory, bytes) {
  await writeFile(path.join(directory, "web_wasm_bg.wasm"), bytes.wasm);
  await writeFile(path.join(directory, "web_wasm.js"), bytes.glue);
}

test("shared frontend plan owns install, threaded WASM, copy, TypeScript, Vite and release checks on every host", async () => {
  const { createFrontendPlan } = await api();
  for (const host of ["linux", "windows", "macos"]) {
    const plan = createFrontendPlan({ jobs: 4 }, { host });
    assert.match(JSON.stringify(plan.commands), /--frozen-lockfile/);
    const wasm = plan.commands.find(({ command }) => command === "wasm-pack");
    // R4a 阶段 1（设计 §6.3 R3-1）：wasm32 链锁定 nightly-2026-09-05 + build-std
    // （flags 在 apps/web-wasm/.cargo/config.toml，按调用目录链生效）——
    // build 命令注入 RUSTUP_TOOLCHAIN；native 链（stable 1.96.1）不受影响。
    assert.ok(!wasm.args.includes("-Z"));
    assert.equal(wasm.env.RUSTUP_TOOLCHAIN, "nightly-2026-09-05");
    assert.equal(wasm.env.CARGO_BUILD_JOBS, "4");
    // 批 9 A7：RAYON 分量退役——断言缺省。
    assert.equal(wasm.env.RAYON_NUM_THREADS, undefined);
    assert.ok(plan.commands.find(({ action }) => action === "copy-wasm"));
    assert.match(JSON.stringify(plan.commands), /typescript.*tsc/);
    assert.match(JSON.stringify(plan.commands), /vite.*build/);
    assert.match(plan.commands.at(-1).args[0], /check-web-release-wasm/);
    assert.equal(plan.commands.at(-1).args[1], plan.frontendDist);
    assert.equal(plan.deadlineMs, 300000);
  }
});

test("默认 frontend plan/dry-run 命令序列保持原契约", async () => {
  const { createFrontendPlan } = await api();
  const plan = createFrontendPlan({ jobs: 4 }, { root: "/repo", host: "linux" });
  assert.deepEqual(plan.commands.map(({ command, args }) => [command, args.map((arg) => arg.startsWith("/repo/") ? `<root>/${arg.slice(6)}` : arg)]), [
    ["pnpm", ["install", "--frozen-lockfile"]],
    ["wasm-pack", ["build", "apps/web-wasm", "--target", "web", "--release", "--out-dir", "<root>/apps/web-wasm/wasm-pack-output/frontend/wasm/pkg"]],
    [process.execPath, ["<root>/scripts/check-web-release-wasm.mjs", "<root>/apps/web-wasm/wasm-pack-output/frontend/wasm/pkg"]],
    ["copy-wasm", ["<root>/apps/web"]],
    [process.execPath, ["<root>/apps/web/node_modules/typescript/bin/tsc", "--build", "--force"]],
    [process.execPath, ["<root>/apps/web/node_modules/vite/bin/vite.js", "build", "--outDir", "<root>/apps/web/dist"]],
    [process.execPath, ["<root>/scripts/check-web-release-wasm.mjs", "<root>/apps/web/dist"]],
  ]);
});

test("copy-wasm 后并行启动 TypeScript 与 Vite，成功、单失败与双失败均保持门禁边界", { timeout: 10000 }, async () => {
  const { createFrontendPlan, executeFrontendBuild } = await api();
  for (const failure of [null, "typescript", "vite", "both"]) {
    const scratch = await mkdtemp(path.join(tmpdir(), "frontend-parallel-"));
    const root = path.join(scratch, "root");
    try {
      await sourceFixture(root);
      await writeFile(path.join(root, "LICENSE"), "fixture license");
      const plan = createFrontendPlan({ jobs: 4 }, { root, host: "linux" });
      const [typescript, vite] = plan.commands.filter(({ args }) => args[0].endsWith("tsc") || args[0].endsWith("vite.js"));
      let release;
      let receipts = 0;
      let identityCaptures = 0;
      const calls = [];
      const build = executeFrontendBuild(plan, {
        withSysroot: async (command, run) => run(command),
        captureIdentity: async () => { identityCaptures++; return { schema: 1, rows: [] }; },
        writeReceipt: async () => { receipts++; },
        commandRunner: async (command) => {
          calls.push(command);
          if (command.command === "wasm-pack") await writePackageFixture(plan.wasmPackage, packageFixture());
          if (command === typescript || command === vite) {
            await new Promise((resolve) => setImmediate(resolve));
            assert.ok(calls.includes(typescript) && calls.includes(vite), "TypeScript 与 Vite 未在任一完成前并行启动");
            if (failure === "both" || failure === (command === typescript ? "typescript" : "vite")) {
              throw new Error(command === typescript ? "typescript failed" : "vite failed");
            }
          }
          if (command.args[0].endsWith("check-web-release-wasm.mjs") && command.args[1] === plan.frontendDist) release = command;
        },
      });
      if (failure === null) await build;
      else {
        const messages = failure === "both" ? ["typescript failed", "vite failed"] : [`${failure} failed`];
        await assert.rejects(build, (error) => {
          assert.ok(error instanceof AggregateError);
          assert.equal(error.errors.length, messages.length);
          for (const [index, message] of messages.entries()) assert.match(error.errors[index], new RegExp(`: ${message}$`));
          return true;
        });
      }
      assert.deepEqual(calls.slice(0, 3), plan.commands.slice(0, 3));
      assert.ok(calls.indexOf(typescript) >= 3);
      assert.ok(calls.indexOf(vite) >= 3);
      if (failure === null) {
        assert.equal(release, plan.commands.at(-1));
        assert.equal(receipts, 1);
        assert.equal(identityCaptures, 2);
      } else {
        assert.equal(release, undefined);
        assert.equal(receipts, 0);
        assert.equal(identityCaptures, 1);
      }
    } finally { await rm(scratch, { recursive: true, force: true }); }
  }
});

test("native UI builds use the same frontend command factory with isolated staging", async () => {
  const { createFrontendCommands } = await import("./frontend-build-plan.mjs");
  const { createBuildPlan, parseBuildArgs } = await import("./build-targets.mjs");
  const plan = createBuildPlan(parseBuildArgs(["webui", "--jobs", "4"]), { host: "linux", buildId: "fixture" });
  const commands = createFrontendCommands({ root: plan.root, host: plan.host, jobs: plan.jobs,
    frontend: plan.frontend, wasmPackage: plan.wasmPackage, staged: true,
    env: { CARGO_BUILD_JOBS: "4", CARGO_TARGET_DIR: plan.cargoDirectory } });
  assert.deepEqual(plan.commands.slice(1, 1 + commands.length), commands);
});

test("WASM copy replaces stale generated files only after source checks succeed", async () => {
  const { createFrontendPlan, executeFrontendBuild } = await api();
  const scratch = path.resolve(import.meta.dirname, "../.tmp");
  await mkdir(scratch, { recursive: true });
  const root = await mkdtemp(path.join(scratch, "frontend-build-"));
  try {
    const sourceRows = await sourceFixture(root);
    await writeFile(path.join(root, "LICENSE"), "fixture license");
    const plan = createFrontendPlan({ jobs: 4 }, { root, host: "linux" });
    await mkdir(plan.wasmPackage, { recursive: true });
    await mkdir(path.join(plan.frontend, "wasm-pkg"), { recursive: true });
    await writeFile(path.join(plan.wasmPackage, "stale-source"), "old generated file");
    await writeFile(path.join(plan.frontend, "wasm-pkg/stale"), "old");
    const bytes = packageFixture();
    const calls = [];
    await executeFrontendBuild(plan, { verifyWasmPackage: async () => ({ reused: false, reason: "test miss" }), withSysroot: async (command, run) => run(command), captureIdentity: async () => ({ schema: 1, rows: [] }), writeReceipt: async () => ({}), commandRunner: async (command) => {
      calls.push(command);
      if (command.command === "wasm-pack") await writePackageFixture(plan.wasmPackage, bytes);
    } });
    assert.deepEqual(await readdir(path.join(plan.frontend, "wasm-pkg")), ["LICENSE", "verified-restore-capability.json", "wasm-build-provenance.json", "web_wasm.js", "web_wasm_bg.wasm"]);
    assert.equal(await readFile(path.join(plan.frontend, "wasm-pkg/LICENSE"), "utf8"), "fixture license");
    assert.equal(await readFile(path.join(plan.frontend, "wasm-pkg/web_wasm.js"), "utf8"), bytes.glue);
    assert.deepEqual(await readFile(path.join(plan.frontend, "wasm-pkg/web_wasm_bg.wasm")), bytes.wasm);
    const provenance = { kind: "wasm-build-provenance", sourceSha256: hash(`${JSON.stringify(sourceRows, null, 2)}\n`), wasmSha256: hash(bytes.wasm), glueSha256: hash(bytes.glue), profile: "release", toolchain: "nightly-2026-09-05", buildConfig: { panic: "unwind", wasmPackNoOpt: null } };
    const provenanceBytes = Buffer.from(`${JSON.stringify(provenance, null, 2)}\n`);
    const capability = { kind: "verified-package", wasmSha256: provenance.wasmSha256, glueSha256: provenance.glueSha256, sourceSha256: provenance.sourceSha256, buildManifestSha256: hash(provenanceBytes), exports: [...requiredExports].sort() };
    assert.deepEqual(await readFile(path.join(plan.frontend, "wasm-pkg/wasm-build-provenance.json")), provenanceBytes);
    assert.deepEqual(await readFile(path.join(plan.frontend, "wasm-pkg/verified-restore-capability.json")), Buffer.from(`${JSON.stringify(capability, null, 2)}\n`));
    assert.match(calls.at(-1).args[0], /check-web-release-wasm/);
    await assert.rejects(executeFrontendBuild(plan, { verifyWasmPackage: async () => ({ reused: false, reason: "test miss" }), withSysroot: async (command, run) => run(command), captureIdentity: async () => ({ schema: 1, rows: [] }), commandRunner: async () => { throw new Error("compiler failed"); } }), /compiler failed/);
    assert.equal(await readFile(path.join(plan.frontend, "wasm-pkg/web_wasm.js"), "utf8"), bytes.glue);
    const failedCalls = [];
    await assert.rejects(executeFrontendBuild(plan, { verifyWasmPackage: async () => ({ reused: false, reason: "test miss" }), withSysroot: async (command, run) => run(command), captureIdentity: async () => ({ schema: 1, rows: [] }), commandRunner: async (command) => {
      failedCalls.push(command);
      if (command.command === "wasm-pack") await writePackageFixture(plan.wasmPackage, packageFixture(true));
      if (command.args[0].endsWith("check-web-release-wasm.mjs")) throw new Error("private diagnostic export");
    } }), /private diagnostic export/);
    assert.equal(await readFile(path.join(plan.frontend, "wasm-pkg/web_wasm.js"), "utf8"), bytes.glue);
    assert.ok(failedCalls.every(({ args }) => !args[0].endsWith("vite.js")));
  } finally { await rm(root, { recursive: true, force: true }); }
});

test("frontend 构建拒绝缺少必需导出的 WASM 包", { timeout: 10000 }, async () => {
  const { createFrontendPlan, executeFrontendBuild } = await api();
  const scratch = path.resolve(import.meta.dirname, "../.tmp");
  await mkdir(scratch, { recursive: true });
  const root = await mkdtemp(path.join(scratch, "frontend-required-capability-"));
  try {
    await sourceFixture(root);
    await writeFile(path.join(root, "LICENSE"), "fixture license");
    const plan = createFrontendPlan({ jobs: 4 }, { root, host: "linux" });
    await mkdir(plan.wasmPackage, { recursive: true });
    await mkdir(path.join(plan.frontend, "wasm-pkg"), { recursive: true });
    await assert.rejects(executeFrontendBuild(plan, { verifyWasmPackage: async () => ({ reused: false, reason: "test miss" }), withSysroot: async (command, run) => run(command), captureIdentity: async () => ({ schema: 1, rows: [] }), commandRunner: async (command) => {
      if (command.command === "wasm-pack") await writePackageFixture(plan.wasmPackage, packageFixture(false, "restore_json"));
      else assert.ok(!command.args[0].endsWith("check-web-release-wasm.mjs"), "缺少必需导出时不得继续发布检查");
    } }), /lack required public function restore_json/);
  } finally { await rm(root, { recursive: true, force: true }); }
});

test("frontend 构建发布完整 identity 收据，identity 漂移时不发布", { timeout: 10000 }, async () => {
  const { createFrontendPlan, executeFrontendBuild } = await api();
  const { writeFrontendBuildReceipt } = await import("./frontend-build-identity.mjs");
  const scratch = await mkdtemp(path.join(tmpdir(), "frontend-receipt-"));
  const root = path.join(scratch, "root");
  const identity = {
    schema: 1,
    rows: [{ path: "apps/web/src/main.ts", bytes: 6, sha256: hash("source") }],
    tools: Object.fromEntries(["node", "pnpm", "wasmPack", "wasmBindgen", "rustc", "binaryen"].map((name) => [name, { name, version: "fixture", executable: `/tool/${name}`, executableSha256: hash(name) }])),
    targetLibraries: { sysroot: "/toolchain", host: "x86_64-unknown-linux-gnu", targets: [
      { triple: "x86_64-unknown-linux-gnu", path: "/toolchain/lib/rustlib/x86_64-unknown-linux-gnu", treeSha256: hash("host libs") },
      { triple: "wasm32-unknown-unknown", path: "/toolchain/lib/rustlib/wasm32-unknown-unknown", treeSha256: hash("wasm libs") },
    ] },
    buildArgs: { jobs: 4, packageManager: "pnpm", pagesBase: null },
    environment: { RUSTUP_TOOLCHAIN: "nightly-2026-09-05", CARGO_BUILD_JOBS: "4", CARGO_ENCODED_RUSTFLAGS: "panic=unwind", RUSTC_WRAPPER: { sourceSha256: hash("wrapper"), ambientContentSha256: null }, LIBOS_WASM_PANIC: "unwind", WASM_PACK_NO_OPT: null },
    sysrootPatches: [],
  };
  try {
    await sourceFixture(root);
    await writeFile(path.join(root, "LICENSE"), "fixture license");
    await mkdir(path.join(root, "apps/web/node_modules/typescript/lib"), { recursive: true });
    await symlink(path.resolve(import.meta.dirname, "../apps/web/node_modules/typescript/lib/typescript.js"), path.join(root, "apps/web/node_modules/typescript/lib/typescript.js"));
    const plan = createFrontendPlan({ jobs: 4 }, { root, host: "linux" });
    const bytes = packageFixture();
    const runner = async (command) => {
      if (command.command === "wasm-pack") await writePackageFixture(plan.wasmPackage, bytes);
      if (command.args[0].endsWith("vite.js")) {
        await mkdir(plan.frontendDist, { recursive: true });
        await writeFile(path.join(plan.frontendDist, "index.html"), "dist");
      }
    };
    let receiptWrites = 0;
    const writeReceipt = async (options) => { receiptWrites++; return writeFrontendBuildReceipt(options); };
    await executeFrontendBuild(plan, { verifyWasmPackage: async () => ({ reused: false, reason: "test miss" }), withSysroot: async (command, run) => run(command), captureIdentity: async () => identity, writeReceipt, commandRunner: runner });
    const receipt = JSON.parse(await readFile(path.join(plan.root, ".tmp/libos-product-build-receipt.json"), "utf8"));
    assert.equal(receiptWrites, 1);
    assert.deepEqual(await readdir(plan.frontendDist), ["index.html"], "前端发布目录不得包含内部构建收据");
    assert.equal(receipt.kind, "frontend-product-build");
    assert.deepEqual(receipt.identity, identity);
    assert.equal(receipt.identitySha256, hash(`${JSON.stringify(identity, null, 2)}\n`));
    assert.equal(receipt.package.wasmSha256, hash(bytes.wasm));
    assert.deepEqual(receipt.distFiles.map(({ path: p }) => p), ["index.html"]);
    receiptWrites = 0;
    let captures = 0;
    const drifted = { ...identity, rows: [{ ...identity.rows[0], sha256: hash("drift") }] };
    await assert.rejects(executeFrontendBuild(plan, { verifyWasmPackage: async () => ({ reused: false, reason: "test miss" }), withSysroot: async (command, run) => run(command), captureIdentity: async () => captures++ === 0 ? identity : drifted, writeReceipt, commandRunner: runner }), /identity|drift/i);
    assert.equal(captures, 2);
    assert.equal(receiptWrites, 0);
    await assert.rejects(readFile(path.join(plan.root, ".tmp/libos-product-build-receipt.json")), { code: "ENOENT" });
  } finally { await rm(scratch, { recursive: true, force: true }); }
});

test("frontend entry supervises the whole build once, and dry-run creates nothing", async () => {
  const { main } = await api();
  const root = await mkdtemp(path.join(tmpdir(), "frontend-supervisor-"));
  try {
    const calls = [];
    await main(["--jobs", "4", "--dry-run"], { root, output: () => {}, run: async (command) => { calls.push(command); } });
    assert.deepEqual(calls, []);
    assert.deepEqual(await readdir(root), []);
    const started = performance.now();
    await main(["--jobs", "4"], { root, output: () => {}, run: async (command) => { calls.push(command); } });
    const elapsed = performance.now() - started;
    assert.equal(calls.length, 1);
    assert.ok(calls[0].timeoutMs <= 299000);
    assert.ok(calls[0].timeoutMs >= 299000 - elapsed - 1);
    assert.equal(calls[0].cleanupReserveMs, 1000);
    assert.equal(calls[0].env.STOCK_FRONTEND_BUILD_WORKER, "1");
    assert.match(calls[0].args[0], /frontend-build\.mjs$/);
  } finally { await rm(root, { recursive: true, force: true }); }
});

test("frontend parser rejects duplicate, unsafe and native-only options", async () => {
  const { parseFrontendArgs } = await api();
  assert.equal(parseFrontendArgs([], 4).jobs, 4);
  assert.equal(parseFrontendArgs(["--package-manager", "corepack"], 4).packageManager, "corepack");
  for (const args of [["--jobs", "0"], ["--jobs"], ["--jobs", "4", "--jobs", "2"], ["--output", "elsewhere"], ["--compile-only"], ["--help", "garbage"], ["--package-manager"], ["--package-manager", "npm"], ["--package-manager", "pnpm", "--package-manager", "corepack"]]) {
    assert.throws(() => parseFrontendArgs(args, 4));
  }
});

test("frontend phase parser accepts explicit phases and rejects duplicate or invalid values", async () => {
  const { parseFrontendArgs } = await api();
  assert.equal(parseFrontendArgs([], 4).phase, "all");
  for (const phase of ["all", "compile", "package"]) assert.equal(parseFrontendArgs(["--phase", phase], 4).phase, phase);
  for (const args of [["--phase"], ["--phase", "other"], ["--phase", "compile", "--phase", "package"], ["--phase=compile", "--phase", "all"]]) {
    assert.throws(() => parseFrontendArgs(args, 4));
  }
});

function identityForEnvironment(identity, environment) {
  return { ...identity, environment: { ...identity.environment,
    WASM_PACK_NO_OPT: Object.hasOwn(environment, "WASM_PACK_NO_OPT") ? environment.WASM_PACK_NO_OPT : null } };
}

async function phaseFixture(root, phase, { optimize, drift = false, panic = "unwind" } = {}) {
  const { createFrontendPlan, executeFrontendBuild } = await api();
  await sourceFixture(root);
  await writeFile(path.join(root, "LICENSE"), "fixture license");
  const plan = createFrontendPlan({ jobs: 4, phase }, { root, host: "linux" });
  const identity = { schema: 1, rows: [], buildArgs: { jobs: 4, packageManager: "pnpm", pagesBase: null }, environment: { RUSTUP_TOOLCHAIN: "nightly-2026-09-05", CARGO_BUILD_JOBS: "4", CARGO_ENCODED_RUSTFLAGS: `panic=${panic}`, RUSTC_WRAPPER: { sourceSha256: hash("wrapper"), ambientContentSha256: null }, LIBOS_WASM_PANIC: panic, WASM_PACK_NO_OPT: null }, tools: { binaryen: { version: "wasm-opt version 132" } }, targetLibraries: {}, sysrootPatches: [] };
  if (phase === "compile") plan.commands.find(({ command }) => command === "wasm-pack").env.LIBOS_WASM_PANIC = panic;
  const calls = [];
  let captures = 0;
  let sysroots = 0;
  let receipts = 0;
  let latestIdentity = identity;
  await executeFrontendBuild(plan, {
    captureIdentity: async ({ environment }) => {
      captures++;
      latestIdentity = identityForEnvironment(identity, environment);
      return drift && captures > 1 ? { ...latestIdentity, rows: [{ path: "drift" }] } : latestIdentity;
    },
    withSysroot: async (command, run) => { sysroots++; assert.equal(command.args.includes("--no-opt"), true); assert.equal(command.env.WASM_PACK_NO_OPT, "1"); return run(command); },
    writeReceipt: async () => { receipts++; },
    optimize: optimize ?? (async ({ input, output }) => { await writeFile(output, await readFile(input)); }),
    commandRunner: async (command) => {
      calls.push(command);
      if (command.command === "wasm-pack") await writePackageFixture(plan.wasmPackage, packageFixture());
    },
  });
  return { plan, identity: latestIdentity, calls, captures, sysroots, receipts };
}

test("compile 只安装并生成 raw WASM，写独立收据且不复制或发布", { timeout: 10000 }, async () => {
  const { FRONTEND_COMPILE_RECEIPT } = await api();
  const scratch = await mkdtemp(path.join(tmpdir(), "frontend-compile-"));
  try {
    const result = await phaseFixture(scratch, "compile");
    assert.deepEqual(result.calls.map(({ command }) => command), ["pnpm", "wasm-pack"]);
    const wasm = result.calls[1];
    const featuresIndex = wasm.args.indexOf("--features");
    assert.equal(featuresIndex === -1 ? wasm.args.at(-1) : wasm.args[featuresIndex - 1], "--no-opt");
    assert.equal(result.sysroots, 1);
    assert.equal(result.captures, 2);
    assert.equal(result.receipts, 0);
    const receipt = JSON.parse(await readFile(path.join(scratch, FRONTEND_COMPILE_RECEIPT), "utf8"));
    assert.deepEqual(receipt.identity, result.identity);
    assert.equal(receipt.jobs, 4);
    assert.equal(receipt.packageManager, "pnpm");
    assert.equal(receipt.pagesBase, null);
    assert.deepEqual(receipt.buildConfig, result.identity.environment);
    assert.equal(receipt.packageDirectory, result.plan.wasmPackage);
    const raw = packageFixture();
    assert.equal(receipt.rawWasmSha256, hash(raw.wasm));
    assert.equal(receipt.rawGlueSha256, hash(raw.glue));
    await assert.rejects(readFile(path.join(scratch, "apps/web/wasm-pkg/web_wasm_bg.wasm")), { code: "ENOENT" });
    await assert.rejects(readFile(path.join(scratch, ".tmp/libos-product-build-receipt.json")), { code: "ENOENT" });
  } finally { await rm(scratch, { recursive: true, force: true }); }
});

test("compile raw metadata 记录 no-opt，默认 all 不复用 raw 包且 package 恢复可复用 metadata", { timeout: 10000 }, async () => {
  const { FRONTEND_COMPILE_RECEIPT, createFrontendPlan } = await api();
  const scratch = await mkdtemp(path.join(tmpdir(), "frontend-compile-reuse-"));
  try {
    await phaseFixture(scratch, "compile");
    const compile = JSON.parse(await readFile(path.join(scratch, FRONTEND_COMPILE_RECEIPT), "utf8"));
    assert.equal(compile.identity.environment.WASM_PACK_NO_OPT, "1");
    assert.equal(compile.buildConfig.WASM_PACK_NO_OPT, "1");
    const raw = packageFixture();
    const declarations = requiredExports.map((name) => `export function ${name}(): void;`).join("\n");
    await writeFile(path.join(compile.packageDirectory, "package.json"), `${JSON.stringify({
      name: "web-wasm", version: "0.1.0", type: "module", main: "web_wasm.js", types: "web_wasm.d.ts",
      files: ["web_wasm_bg.wasm", "web_wasm.js", "web_wasm.d.ts"],
    }, null, 2)}\n`);
    await writeFile(path.join(compile.packageDirectory, "web_wasm.d.ts"), `${declarations}\n`);
    await writeFile(path.join(compile.packageDirectory, "web_wasm_bg.wasm.d.ts"), `${declarations}\n`);
    const rawMetadata = JSON.parse(await readFile(path.join(compile.packageDirectory, "wasm-build-provenance.json"), "utf8"));
    assert.equal(rawMetadata.buildConfig.wasmPackNoOpt, "1");
    const defaultCommand = createFrontendPlan({ jobs: 4 }, { root: scratch, host: "linux" }).commands.find(({ command }) => command === "wasm-pack");
    assert.deepEqual(await verifyReusableWasmPackage({ root: scratch, outDir: compile.packageDirectory, command: defaultCommand }), {
      reused: false, reason: "WASM package build config drifted",
    });
    const packaged = await phaseFixture(scratch, "package");
    assert.equal(packaged.identity.environment.WASM_PACK_NO_OPT, Object.hasOwn(process.env, "WASM_PACK_NO_OPT") ? process.env.WASM_PACK_NO_OPT : null);
    const releaseMetadata = JSON.parse(await readFile(path.join(compile.packageDirectory, "wasm-build-provenance.json"), "utf8"));
    assert.deepEqual(releaseMetadata.buildConfig, { panic: "unwind", wasmPackNoOpt: null });
    assert.deepEqual(await verifyReusableWasmPackage({ root: scratch, outDir: compile.packageDirectory, command: defaultCommand }), { reused: true });
    assert.equal(hash(await readFile(path.join(compile.packageDirectory, "web_wasm_bg.wasm"))), hash(raw.wasm));
  } finally { await rm(scratch, { recursive: true, force: true }); }
});

test("package 保留 abort provenance 且最终包可复用", { timeout: 10000 }, async () => {
  const { FRONTEND_COMPILE_RECEIPT, createFrontendPlan } = await api();
  const scratch = await mkdtemp(path.join(tmpdir(), "frontend-abort-package-"));
  try {
    await phaseFixture(scratch, "compile", { panic: "abort" });
    const compile = JSON.parse(await readFile(path.join(scratch, FRONTEND_COMPILE_RECEIPT), "utf8"));
    assert.equal(compile.identity.environment.LIBOS_WASM_PANIC, "abort");
    assert.equal(compile.identity.environment.WASM_PACK_NO_OPT, "1");
    const declarations = requiredExports.map((name) => `export function ${name}(): void;`).join("\n");
    await writeFile(path.join(compile.packageDirectory, "package.json"), `${JSON.stringify({
      name: "web-wasm", version: "0.1.0", type: "module", main: "web_wasm.js", types: "web_wasm.d.ts",
      files: ["web_wasm_bg.wasm", "web_wasm.js", "web_wasm.d.ts"],
    }, null, 2)}\n`);
    await writeFile(path.join(compile.packageDirectory, "web_wasm.d.ts"), `${declarations}\n`);
    await writeFile(path.join(compile.packageDirectory, "web_wasm_bg.wasm.d.ts"), `${declarations}\n`);
    const rawMetadata = JSON.parse(await readFile(path.join(compile.packageDirectory, "wasm-build-provenance.json"), "utf8"));
    assert.deepEqual(rawMetadata.buildConfig, { panic: "abort", wasmPackNoOpt: "1" });
    await phaseFixture(scratch, "package", { panic: "abort" });
    const releaseMetadata = JSON.parse(await readFile(path.join(compile.packageDirectory, "wasm-build-provenance.json"), "utf8"));
    assert.deepEqual(releaseMetadata.buildConfig, { panic: "abort", wasmPackNoOpt: null });
    const defaultCommand = createFrontendPlan({ jobs: 4 }, { root: scratch, host: "linux" }).commands.find(({ command }) => command === "wasm-pack");
    const abortCommand = { ...defaultCommand, env: { ...defaultCommand.env, LIBOS_WASM_PANIC: "abort", WASM_PACK_NO_OPT: null } };
    assert.deepEqual(await verifyReusableWasmPackage({ root: scratch, outDir: compile.packageDirectory, command: abortCommand }), { reused: true });
  } finally { await rm(scratch, { recursive: true, force: true }); }
});

test("compile identity 漂移时不发布收据，optimize 失败不替换 raw WASM", { timeout: 10000 }, async () => {
  const scratch = await mkdtemp(path.join(tmpdir(), "frontend-compile-drift-"));
  try {
    await assert.rejects(phaseFixture(scratch, "compile", { drift: true }), /identity|drift/i);
    await assert.rejects(readFile(path.join(scratch, ".tmp/frontend-build-compile.json")), { code: "ENOENT" });
  } finally { await rm(scratch, { recursive: true, force: true }); }
});

test("package 校验 compile 收据后 optimize、重建 metadata 并完成发布", { timeout: 10000 }, async () => {
  const { FRONTEND_COMPILE_RECEIPT } = await api();
  const scratch = await mkdtemp(path.join(tmpdir(), "frontend-package-"));
  try {
    await phaseFixture(scratch, "compile");
    const compile = JSON.parse(await readFile(path.join(scratch, FRONTEND_COMPILE_RECEIPT), "utf8"));
    const raw = packageFixture();
    await writeFile(path.join(compile.packageDirectory, "wasm-build-provenance.json"), "stale metadata");
    await writeFile(path.join(compile.packageDirectory, "verified-restore-capability.json"), "stale capability");
    const optimized = packageFixture();
    optimized.wasm = Buffer.from(optimized.wasm);
    let optimizerCalls = 0;
    const result = await phaseFixture(scratch, "package", { optimize: async ({ input, output, binaryen }) => {
      optimizerCalls++;
      assert.equal(binaryen, "wasm-opt version 132");
      assert.deepEqual(await readFile(input), raw.wasm);
      assert.ok(output.startsWith(`${compile.packageDirectory}${path.sep}.optimize-`));
      await writeFile(output, optimized.wasm);
    } });
    assert.equal(optimizerCalls, 1);
    assert.equal(result.sysroots, 0);
    assert.equal(result.receipts, 1);
    assert.deepEqual(result.calls.map(({ command }) => command), [process.execPath, process.execPath, process.execPath, process.execPath]);
    assert.equal(result.calls[0].args[1], result.plan.wasmPackage);
    assert.deepEqual(await readFile(path.join(result.plan.frontend, "wasm-pkg/web_wasm_bg.wasm")), optimized.wasm);
    const provenance = JSON.parse(await readFile(path.join(result.plan.frontend, "wasm-pkg/wasm-build-provenance.json"), "utf8"));
    assert.equal(provenance.wasmSha256, hash(optimized.wasm));
    assert.equal(provenance.glueSha256, hash(raw.glue));
    assert.equal(result.calls.at(-1).args[1], result.plan.frontendDist);
  } finally { await rm(scratch, { recursive: true, force: true }); }
});

test("package 拒绝 compile 收据 identity、参数、路径、raw hash 与 metadata 漂移", { timeout: 10000 }, async () => {
  const { FRONTEND_COMPILE_RECEIPT } = await api();
  const mutations = [
    (receipt) => { receipt.identity.rows = [{ path: "drift" }]; },
    (receipt) => { receipt.jobs = 2; },
    (receipt) => { receipt.packageManager = "corepack"; },
    (receipt) => { receipt.pagesBase = "/other/"; },
    (receipt) => { receipt.buildConfig.LIBOS_WASM_PANIC = "abort"; },
    (receipt) => { receipt.packageDirectory = "/tmp/other-package"; },
    (receipt) => { receipt.rawWasmSha256 = "0".repeat(64); },
    (receipt) => { receipt.rawGlueSha256 = "0".repeat(64); },
    (receipt) => { receipt.extra = true; },
  ];
  for (const mutate of mutations) {
    const scratch = await mkdtemp(path.join(tmpdir(), "frontend-package-drift-"));
    try {
      const compiled = await phaseFixture(scratch, "compile");
      const filename = path.join(scratch, FRONTEND_COMPILE_RECEIPT);
      const receipt = JSON.parse(await readFile(filename, "utf8"));
      mutate(receipt);
      await writeFile(filename, JSON.stringify(receipt));
      const wasmBefore = await readFile(path.join(compiled.plan.wasmPackage, "web_wasm_bg.wasm"));
      let optimized = false;
      await assert.rejects(phaseFixture(scratch, "package", { optimize: async () => { optimized = true; } }), /compile receipt|receipt|identity|参数|漂移/i);
      assert.equal(optimized, false);
      assert.deepEqual(await readFile(path.join(compiled.plan.wasmPackage, "web_wasm_bg.wasm")), wasmBefore);
    } finally { await rm(scratch, { recursive: true, force: true }); }
  }
});

test("compile 将 --no-opt 插在 --features 前，失败或 optimize 失败保留 raw 且不继续发布", { timeout: 10000 }, async () => {
  const { FRONTEND_COMPILE_RECEIPT, createFrontendPlan, executeFrontendBuild } = await api();
  const scratch = await mkdtemp(path.join(tmpdir(), "frontend-phase-failure-"));
  try {
    await sourceFixture(scratch);
    await writeFile(path.join(scratch, "LICENSE"), "fixture license");
    const identity = { schema: 1, rows: [], buildArgs: { jobs: 4, packageManager: "pnpm", pagesBase: null }, tools: { binaryen: { version: "wasm-opt version 132" } }, targetLibraries: {}, sysrootPatches: [], environment: { RUSTUP_TOOLCHAIN: "nightly-2026-09-05", CARGO_BUILD_JOBS: "4", CARGO_ENCODED_RUSTFLAGS: "panic=unwind", RUSTC_WRAPPER: { sourceSha256: hash("wrapper"), ambientContentSha256: null }, LIBOS_WASM_PANIC: "unwind", WASM_PACK_NO_OPT: null } };
    const plan = createFrontendPlan({ jobs: 4, phase: "compile" }, { root: scratch, host: "linux" });
    const captureIdentity = async ({ environment }) => identityForEnvironment(identity, environment);
    plan.commands[1].args.push("--features", "verification-harness");
    await assert.rejects(executeFrontendBuild(plan, { captureIdentity, withSysroot: async (command, run) => {
      assert.equal(command.args.indexOf("--features"), command.args.indexOf("--no-opt") + 1);
      throw new Error("compile failed");
    }, commandRunner: async () => {} }), /compile failed/);
    await assert.rejects(readFile(path.join(scratch, FRONTEND_COMPILE_RECEIPT)), { code: "ENOENT" });
    plan.commands[1].args.splice(plan.commands[1].args.indexOf("verification-harness"), 1);
    plan.commands[1].args.splice(plan.commands[1].args.indexOf("--features"), 1);
    await executeFrontendBuild(plan, { captureIdentity, withSysroot: async (command, run) => run(command), commandRunner: async (command) => {
      if (command.command === "wasm-pack") await writePackageFixture(plan.wasmPackage, packageFixture());
    } });
    const raw = await readFile(path.join(plan.wasmPackage, "web_wasm_bg.wasm"));
    const packagePlan = createFrontendPlan({ jobs: 4, phase: "package" }, { root: scratch, host: "linux" });
    let copies = 0;
    await assert.rejects(executeFrontendBuild(packagePlan, { captureIdentity, optimize: async () => { throw new Error("optimizer failed"); }, writeReceipt: async () => { throw new Error("must not publish"); }, commandRunner: async () => { copies++; } }), /optimizer failed/);
    assert.deepEqual(await readFile(path.join(plan.wasmPackage, "web_wasm_bg.wasm")), raw);
    assert.equal(copies, 0);
    await writeFile(path.join(plan.wasmPackage, "web_wasm_bg.wasm"), "tampered");
    await assert.rejects(executeFrontendBuild(packagePlan, { captureIdentity, optimize: async () => { throw new Error("must not optimize"); }, commandRunner: async () => {} }), /rawWasmSha256/);
  } finally { await rm(scratch, { recursive: true, force: true }); }
});

test("Pages frontend explicitly uses repository base and production pages mode, without changing ordinary builds", async () => {
  const { parseFrontendArgs, createFrontendPlan } = await api();
  const options = parseFrontendArgs(["--pages-base", "/stock_market_game/", "--jobs", "4"]);
  const plan = createFrontendPlan(options, { host: "linux" });
  const vite = plan.commands.find(({ args }) => args[0].endsWith("vite.js"));
  assert.ok(vite.args.includes("pages"));
  assert.ok(vite.args.includes("/stock_market_game/"));
  const ordinary = createFrontendPlan({ jobs: 4 }, { host: "linux" }).commands.find(({ args }) => args[0].endsWith("vite.js"));
  assert.ok(!ordinary.args.includes("pages"));
  assert.equal(parseFrontendArgs(["--pages-base", "/stock.game/"]).pagesBase, "/stock.game/");
  for (const base of ["//evil/", "https://evil/", "/../", "/game", "/game/?x=1"]) assert.throws(() => parseFrontendArgs(["--pages-base", base]));
});

test("WASM copy refuses a symlink destination without changing the referenced files", async () => {
  const { createFrontendPlan, executeFrontendBuild } = await api();
  const scratch = path.resolve(import.meta.dirname, "../.tmp");
  await mkdir(scratch, { recursive: true });
  const root = await mkdtemp(path.join(scratch, "frontend-link-"));
  try {
    await sourceFixture(root);
    await writeFile(path.join(root, "LICENSE"), "fixture license");
    const plan = createFrontendPlan({ jobs: 4 }, { root, host: "linux" });
    const unrelated = path.join(root, "unrelated");
    await mkdir(plan.wasmPackage, { recursive: true });
    await mkdir(plan.frontend, { recursive: true });
    await mkdir(unrelated);
    await writeFile(path.join(unrelated, "keep"), "user data");
    await symlink(unrelated, path.join(plan.frontend, "wasm-pkg"), process.platform === "win32" ? "junction" : "dir");
    await assert.rejects(executeFrontendBuild(plan, { verifyWasmPackage: async () => ({ reused: false, reason: "test miss" }), withSysroot: async (command, run) => run(command), captureIdentity: async () => ({ schema: 1, rows: [] }), commandRunner: async (command) => {
      if (command.command === "wasm-pack") await writePackageFixture(plan.wasmPackage, packageFixture());
    } }), /symbolic link/);
    assert.equal(await readFile(path.join(unrelated, "keep"), "utf8"), "user data");
  } finally { await rm(root, { recursive: true, force: true }); }
});

test("legacy shell and batch frontend entries delegate to the shared build instead of duplicating it", async () => {
  for (const extension of ["sh", "bat"]) {
    const script = await readFile(new URL(`./wasm-build.${extension}`, import.meta.url), "utf8");
    assert.match(script, /frontend-build\.mjs.*--package-manager corepack/);
    assert.doesNotMatch(script, /wasm-pack build|pnpm.*--filter web build|xcopy|cp -r/);
  }
});


test("frontend 构建在 LICENSE 变更后阻断后续复制", { timeout: 10000 }, async () => {
  const { createFrontendPlan, executeFrontendBuild } = await api();
  const scratch = path.resolve(import.meta.dirname, "../.tmp");
  await mkdir(scratch, { recursive: true });
  const root = await mkdtemp(path.join(scratch, "w0l-frontend-license-"));
  try {
    await mkdir(path.join(root, "apps/web-wasm/src"), { recursive: true });
    await mkdir(path.join(root, "packages/engine/src"), { recursive: true });
    await mkdir(path.join(root, "packages/libos/src"), { recursive: true });
    await mkdir(path.join(root, ".cargo"), { recursive: true });
    await mkdir(path.join(root, "apps/web-wasm/.cargo"), { recursive: true });
    await writeFile(path.join(root, "apps/web-wasm/Cargo.toml"), '[package]\nlicense-file = "../../LICENSE"\nwasm-bindgen = "=0.2.122"\n');
    await writeFile(path.join(root, "packages/engine/Cargo.toml"), "[package]\n");
    await writeFile(path.join(root, "packages/libos/Cargo.toml"), "[package]\n");
    await writeFile(path.join(root, "Cargo.toml"), "[workspace]\n");
    await writeFile(path.join(root, "Cargo.lock"), 'version = 4\n\n[[package]]\nname = "wasm-bindgen"\nversion = "0.2.122"\n');
    await writeFile(path.join(root, "rust-toolchain.toml"), "[toolchain]\nchannel = \"nightly-2026-09-05\"\n");
    await writeFile(path.join(root, ".cargo/config.toml"), "[build]\n");
    await writeFile(path.join(root, "apps/web-wasm/.cargo/config.toml"), "[build]\n");
    await writeFile(path.join(root, "apps/web-wasm/src/lib.rs"), "// fixture\n");
    await writeFile(path.join(root, "packages/engine/src/lib.rs"), "// fixture\n");
    await writeFile(path.join(root, "packages/libos/src/lib.rs"), "// fixture\n");
    await writeFile(path.join(root, "LICENSE"), "fixture license");
    const plan = createFrontendPlan({ jobs: 4 }, { root, host: "linux" });
    await assert.rejects(executeFrontendBuild(plan, { verifyWasmPackage: async () => ({ reused: false, reason: "test miss" }), withSysroot: async (command, run) => run(command), captureIdentity: async () => ({ schema: 1, rows: [] }), commandRunner: async (command) => {
      if (command.command === "wasm-pack") await writeFile(path.join(root, "LICENSE"), "changed");
      else assert.ok(!command.args[0].endsWith("check-web-release-wasm.mjs"), "LICENSE failure must stop release checks");
    } }), /LICENSE.*changed/);
  } finally { await rm(root, { recursive: true, force: true }); }
});

test("受控 sysroot 仅在 wasm-pack 期间注入，成功和失败均清理", { timeout: 10000 }, async () => {
  const { withFrontendWasmSysroot } = await import("./frontend-wasm-sysroot.mjs");
  const scratch = await mkdtemp(path.join(tmpdir(), "frontend-sysroot-test-"));
  try {
    let prepared;
    const preparedRoots = [];
    const command = { command: "wasm-pack", env: { RUSTUP_TOOLCHAIN: "nightly-2026-09-05" } };
    const options = { tempRoot: scratch, environment: {}, resolveRustc: async () => "/toolchain/bin/rustc", prepare: async (rustc, dest) => { assert.equal(rustc, "/toolchain/bin/rustc"); prepared = dest; await mkdir(dest); }, compile: async (rustc, args) => { assert.equal(rustc, "/toolchain/bin/rustc"); assert.match(args[0], /rustc-wrapper\.rs$/); }, host: "linux" };
    await withFrontendWasmSysroot(command, async (configured) => {
      assert.equal(configured.env.WASM_PANIC_SYSROOT, prepared);
      assert.match(configured.env.RUSTC_WRAPPER, /rustc-wrapper$/);
      assert.equal(configured.env.LIBOS_WASM_PANIC, "unwind");
      assert.equal(command.env.RUSTC_WRAPPER, undefined);
    }, options);
    assert.deepEqual(await readdir(scratch), []);
    preparedRoots.push(prepared);
    await withFrontendWasmSysroot(command, async (configured) => {
      prepared = path.dirname(path.dirname(configured.env.WASM_PANIC_SYSROOT));
    }, options);
    assert.notEqual(preparedRoots[0], prepared, "每次构建必须创建独立临时 sysroot");
    assert.deepEqual(await readdir(scratch), []);
    await assert.rejects(withFrontendWasmSysroot(command, async () => { throw new Error("compiler failed"); }, options), /compiler failed/);
    assert.deepEqual(await readdir(scratch), []);
    await assert.rejects(withFrontendWasmSysroot(command, async () => assert.fail("构建不应执行"), { ...options, prepare: async () => { throw new Error("源校验失败"); } }), /源校验失败/);
    assert.deepEqual(await readdir(scratch), []);
    await assert.rejects(withFrontendWasmSysroot(command, async () => {}, { ...options, environment: { RUSTC_WRAPPER: "existing" } }), /RUSTC_WRAPPER/);
    await withFrontendWasmSysroot(command, async (configured) => assert.match(configured.env.RUSTC_WRAPPER, /rustc-wrapper\.exe$/), { ...options, host: "windows" });
    await assert.rejects(withFrontendWasmSysroot(command, async () => assert.fail("构建不应执行"), { ...options, compile: async () => { throw new Error("wrapper 编译失败"); } }), /wrapper 编译失败/);
    assert.deepEqual(await readdir(scratch), []);
  } finally { await rm(scratch, { recursive: true, force: true }); }
});

test("验证命中时跳过 wasm-pack 与 sysroot，但保留复制、门禁和收据", { timeout: 10000 }, async () => {
  const { createFrontendPlan, executeFrontendBuild } = await api();
  const scratch = await mkdtemp(path.join(tmpdir(), "frontend-wasm-reuse-"));
  const root = path.join(scratch, "root");
  try {
    await sourceFixture(root);
    await writeFile(path.join(root, "LICENSE"), "fixture license");
    const plan = createFrontendPlan({ jobs: 4 }, { root, host: "linux" });
    const bytes = packageFixture();
    await mkdir(plan.wasmPackage, { recursive: true });
    await writePackageFixture(plan.wasmPackage, bytes);
    await writeFile(path.join(plan.wasmPackage, "LICENSE"), "fixture license");
    const calls = [];
    let sysrootCalls = 0;
    let verified;
    let receipts = 0;
    let identityCaptures = 0;
    const messages = [];
    const originalWrite = process.stdout.write;
    process.stdout.write = (chunk) => { messages.push(String(chunk)); return true; };
    try {
      await executeFrontendBuild(plan, {
        verifyWasmPackage: async (options) => { verified = options; return { reused: true }; },
        withSysroot: async () => { sysrootCalls++; assert.fail("命中时不得创建 sysroot"); },
        captureIdentity: async () => { identityCaptures++; return { schema: 1, rows: [] }; },
        writeReceipt: async () => { receipts++; },
        commandRunner: async (command) => { calls.push(command); },
      });
    } finally { process.stdout.write = originalWrite; }
    assert.equal(verified.root, root);
    assert.equal(verified.outDir, plan.wasmPackage);
    assert.deepEqual(verified.command, plan.commands.find(({ command }) => command === "wasm-pack"));
    assert.equal(verified.environment, process.env);
    assert.equal(sysrootCalls, 0);
    assert.ok(calls.every(({ command }) => command !== "wasm-pack"));
    assert.ok(calls.some(({ action }) => action === "copy-wasm") === false);
    assert.equal(calls.filter(({ args }) => args[0].endsWith("check-web-release-wasm.mjs")).length, 2);
    assert.equal(identityCaptures, 2);
    assert.equal(receipts, 1);
    assert.equal(await readFile(path.join(plan.frontend, "wasm-pkg/web_wasm_bg.wasm")).then((value) => value.equals(bytes.wasm)), true);
    assert.ok(messages.some((message) => message.includes("[frontend build] wasm package reuse")));
  } finally { await rm(scratch, { recursive: true, force: true }); }
});

test("验证未命中时打印原因并继续清理重建", { timeout: 10000 }, async () => {
  const { createFrontendPlan, executeFrontendBuild } = await api();
  const scratch = await mkdtemp(path.join(tmpdir(), "frontend-wasm-reuse-miss-"));
  const root = path.join(scratch, "root");
  try {
    await sourceFixture(root);
    await writeFile(path.join(root, "LICENSE"), "fixture license");
    const plan = createFrontendPlan({ jobs: 4 }, { root, host: "linux" });
    await mkdir(plan.wasmPackage, { recursive: true });
    await writeFile(path.join(plan.wasmPackage, "stale"), "old");
    let sysrootCalls = 0;
    const calls = [];
    const messages = [];
    const originalWrite = process.stdout.write;
    process.stdout.write = (chunk) => { messages.push(String(chunk)); return true; };
    try {
      await executeFrontendBuild(plan, {
        verifyWasmPackage: async () => ({ reused: false, reason: "WASM bytes drifted" }),
        withSysroot: async (command, run) => { sysrootCalls++; return run(command); },
        captureIdentity: async () => ({ schema: 1, rows: [] }),
        writeReceipt: async () => ({}),
        commandRunner: async (command) => {
          calls.push(command);
          if (command.command === "wasm-pack") {
            await assert.rejects(readFile(path.join(plan.wasmPackage, "stale")), { code: "ENOENT" });
            await writePackageFixture(plan.wasmPackage, packageFixture());
          }
        },
      });
    } finally { process.stdout.write = originalWrite; }
    assert.equal(sysrootCalls, 1);
    assert.equal(calls.filter(({ command }) => command === "wasm-pack").length, 1);
    assert.ok(messages.some((message) => message.includes("WASM bytes drifted")));
    assert.ok(messages.some((message) => message.trim() === "[frontend build] wasm package reuse") === false);
  } finally { await rm(scratch, { recursive: true, force: true }); }
});

test("frontend supervisor 在 deadline 失败后清理 worker 的 sysroot 父目录", { timeout: 10000 }, async () => {
  const { main } = await api();
  let owned;
  await assert.rejects(main(["--jobs", "4"], { output: () => {}, run: async ({ env }) => {
    owned = env.STOCK_FRONTEND_SYSROOT_TEMP_ROOT;
    await mkdir(path.join(owned, "worker-sysroot"));
    throw new Error("deadline exhausted");
  } }), /deadline exhausted/);
  await assert.rejects(readdir(owned), { code: "ENOENT" });
});
