import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { chmod, link, mkdir, mkdtemp, readFile, rename, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { captureDistFiles, captureFrontendBuildIdentity, captureFrontendTools, frontendIdentitySha256, resolveWasmBindgenExecutable, verifyReusableFrontendDist } from "./frontend-build-identity.mjs";
import { FRONTEND_DIST_GATE_RED, FRONTEND_DIST_REUSE_MISS, captureFrontendTargetLibraries } from "./frontend-build-identity.mjs";
import { hashSourceTree } from "./wasm-panic/prepare-sysroot.mjs";

const hash = (bytes) => createHash("sha256").update(bytes).digest("hex");
const targetLibraries = () => ({ sysroot: "/toolchain", host: "x86_64-unknown-linux-gnu", targets: [
  { triple: "x86_64-unknown-linux-gnu", path: "/toolchain/lib/rustlib/x86_64-unknown-linux-gnu", treeSha256: hash("host libs") },
  { triple: "wasm32-unknown-unknown", path: "/toolchain/lib/rustlib/wasm32-unknown-unknown", treeSha256: hash("wasm libs") },
] });
const identity = () => ({ schema: 1, rows: [{ path: "apps/web/src/main.ts", bytes: 6, sha256: hash("source") }], tools: Object.fromEntries(["node", "pnpm", "wasmPack", "wasmBindgen", "rustc", "binaryen"].map((name) => [name, { name, version: "fixture", executable: `/tool/${name}`, executableSha256: hash(name) }])), buildArgs: { jobs: 4, packageManager: "pnpm", pagesBase: null }, environment: { RUSTUP_TOOLCHAIN: "nightly-2026-09-05", CARGO_BUILD_JOBS: "4", CARGO_ENCODED_RUSTFLAGS: "panic=unwind", RUSTC_WRAPPER: { sourceSha256: hash("wrapper"), ambientContentSha256: null }, LIBOS_WASM_PANIC: "unwind", WASM_PACK_NO_OPT: null }, sysrootPatches: [], targetLibraries: targetLibraries() });

async function fixture({ extraRawExport = false } = {}) {
  const root = await mkdtemp(path.join(tmpdir(), "frontend-dist-reuse-"));
  const dist = path.join(root, "apps/web/dist");
  const pkg = path.join(root, "apps/web/wasm-pkg");
  await mkdir(dist, { recursive: true });
  await mkdir(path.join(dist, "assets"), { recursive: true });
  await mkdir(pkg, { recursive: true });
  await mkdir(path.join(root, "apps/web/src"), { recursive: true });
  await writeFile(path.join(root, "apps/web/src/main.ts"), "source");
  const wasm = extraRawExport
    ? Buffer.from([0, 97, 115, 109, 1, 0, 0, 0, 1, 4, 1, 96, 0, 0, 3, 3, 2, 0, 0, 7, 32, 2, 12, ...Buffer.from("restore_json"), 0, 0, 13, ...Buffer.from("raw_wasm_only"), 0, 1, 10, 7, 2, 2, 0, 11, 2, 0, 11])
    : Buffer.from([0, 97, 115, 109, 1, 0, 0, 0, 1, 4, 1, 96, 0, 0, 3, 2, 1, 0, 7, 16, 1, 12, ...Buffer.from("restore_json"), 0, 0, 10, 4, 1, 2, 0, 11]);
  const glue = Buffer.from("export function restore_json() {}\n");
  const provenanceBytes = Buffer.from(`${JSON.stringify({ kind: "wasm-build-provenance", sourceSha256: hash("rust"), wasmSha256: hash(wasm), glueSha256: hash(glue), profile: "release", toolchain: "nightly-2026-09-05", buildConfig: { panic: "unwind", wasmPackNoOpt: null } }, null, 2)}\n`);
  const capability = { kind: "verified-package", wasmSha256: hash(wasm), glueSha256: hash(glue), sourceSha256: hash("rust"), buildManifestSha256: hash(provenanceBytes), exports: ["restore_json"] };
  await writeFile(path.join(pkg, "web_wasm_bg.wasm"), wasm);
  await writeFile(path.join(pkg, "web_wasm.js"), glue);
  await writeFile(path.join(pkg, "wasm-build-provenance.json"), provenanceBytes);
  await writeFile(path.join(pkg, "verified-restore-capability.json"), JSON.stringify(capability));
  await writeFile(path.join(dist, "index.html"), "<html/>\n");
  await writeFile(path.join(dist, "assets/web_wasm_bg-abc123.wasm"), wasm);
  await writeFile(path.join(dist, "assets/worker-abc123.js"), 'const url=new URL(`/assets/web_wasm_bg-abc123.wasm`,import.meta.url);const memory=new WebAssembly.Memory({initial:1,maximum:32768,shared:true});export{restore_json}from"./shared.js";');
  await writeFile(path.join(dist, "assets/shared.js"), 'const memory=new WebAssembly.Memory({initial:1,maximum:32768,shared:true});export function restore_json(){}');
  const provenance = JSON.parse(provenanceBytes);
  const receipt = { schema: 1, kind: "frontend-product-build", identity: identity(), identitySha256: frontendIdentitySha256(identity()),
    package: { provenance, capability, provenanceSha256: hash(provenanceBytes), capabilitySha256: hash(JSON.stringify(capability)), wasmSha256: hash(wasm), glueSha256: hash(glue), exports: ["restore_json"] },
    distFiles: await captureDistFiles(dist), startedAt: "2026-12-04T00:00:00.000Z", finishedAt: "2026-12-04T00:00:01.000Z" };
  receipt.distSha256 = hash(`${JSON.stringify(receipt.distFiles, null, 2)}\n`);
  await mkdir(path.join(root, ".tmp"), { recursive: true });
  await writeFile(path.join(root, ".tmp/libos-product-build-receipt.json"), `${JSON.stringify(receipt, null, 2)}\n`);
  return { root, dist, pkg, receipt, wasm, glue };
}

const options = (f, extra = {}) => ({ root: f.root, distDirectory: f.dist, captureIdentity: async () => identity(),
  verifyRelease: async () => ["assets/web_wasm_bg-abc123.wasm"], verifyShared: async () => ["assets/web_wasm_bg-abc123.wasm"], readPackage: async () => f.receipt.package, ...extra });

test("frontend identity 覆盖固定 manifest、web/wasm/engine/libos/scripts 并排除生成目录", async () => {
  const root = await mkdtemp(path.join(tmpdir(), "frontend-identity-"));
  try {
    for (const relative of ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".cargo/config.toml", "pnpm-lock.yaml", "pnpm-workspace.yaml", "package.json", "apps/web/src/a.ts", "apps/web-wasm/src/lib.rs", "packages/engine/src/lib.rs", "packages/libos/src/lib.rs", "scripts/a.mjs"]) {
      await mkdir(path.dirname(path.join(root, relative)), { recursive: true });
      await writeFile(path.join(root, relative), relative);
    }
    for (const relative of ["apps/web/node_modules/x", "apps/web/dist/x", "apps/web-wasm/wasm-pack-output/x", "target/x", "scripts/.tmp/x"]) {
      await mkdir(path.dirname(path.join(root, relative)), { recursive: true });
      await writeFile(path.join(root, relative), "generated");
    }
    const captured = await captureFrontendBuildIdentity({ root, jobs: 4, captureTools: async () => ({}), captureTargetLibraries: async () => targetLibraries(), captureSysrootPatches: async () => [], resolveWasmFlags: async () => ["panic=unwind"] });
    assert.deepEqual(captured.targetLibraries, targetLibraries());
    assert.deepEqual(captured.rows.map(({ path: p }) => p), [".cargo/config.toml", "Cargo.lock", "Cargo.toml", "apps/web-wasm/src/lib.rs", "apps/web/src/a.ts", "package.json", "packages/engine/src/lib.rs", "packages/libos/src/lib.rs", "pnpm-lock.yaml", "pnpm-workspace.yaml", "rust-toolchain.toml", "scripts/a.mjs"]);
    assert.equal(frontendIdentitySha256(captured), hash(`${JSON.stringify(captured, null, 2)}\n`));
  } finally { await rm(root, { recursive: true, force: true }); }
});

test("identity 记录锁定 rustc sysroot 的 host/wasm 完整目标库树 SHA 并随漂移变化", { timeout: 10000 }, async () => {
  const root = await mkdtemp(path.join(tmpdir(), "frontend-target-libraries-"));
  try {
    const sysroot = path.join(root, "sysroot");
    const host = "x86_64-unknown-linux-gnu";
    for (const triple of [host, "wasm32-unknown-unknown"]) {
      const directory = path.join(sysroot, "lib/rustlib", triple, "lib");
      await mkdir(directory, { recursive: true });
      await writeFile(path.join(directory, "std.rlib"), triple);
    }
    const execute = async (executable, args) => {
      assert.equal(executable, "/tool/rustc");
      if (args[0] === "-vV") return { stdout: `rustc 1.99.0-nightly\ncommit-hash: 0ed41eb4142dda2df61eb1145a312c1a9d62eb56\nhost: ${host}\n` };
      assert.deepEqual(args, ["--print", "sysroot"]);
      return { stdout: `${sysroot}\n` };
    };
    const captured = await captureFrontendTargetLibraries({ rustc: { executable: "/tool/rustc" } }, {}, execute);
    assert.equal(captured.sysroot, sysroot);
    assert.deepEqual(captured.targets.map(({ triple }) => triple), [host, "wasm32-unknown-unknown"]);
    for (const target of captured.targets) assert.equal(target.treeSha256, await hashSourceTree(target.path));
    await writeFile(path.join(sysroot, "lib/rustlib/wasm32-unknown-unknown/lib/extra.rlib"), "drift");
    const drifted = await captureFrontendTargetLibraries({ rustc: { executable: "/tool/rustc" } }, {}, execute);
    assert.notEqual(drifted.targets[1].treeSha256, captured.targets[1].treeSha256);
  } finally { await rm(root, { recursive: true, force: true }); }
});

test("tool identity 捕获实际版本与 executable SHA，并拒绝 Binaryen 漂移", { timeout: 10000 }, async () => {
  const root = await mkdtemp(path.join(tmpdir(), "frontend-tools-"));
  const bin = path.join(root, "bin");
  await mkdir(bin);
  try {
    await writeFile(path.join(root, "package.json"), JSON.stringify({ packageManager: "pnpm@11.19.0" }));
    const scripts = { pnpm: "11.19.0", "wasm-pack": "wasm-pack 0.13.1", "wasm-bindgen": "wasm-bindgen 0.2.122", rustc: "rustc 1.99.0-nightly", rustup: "", "wasm-opt": "wasm-opt version 132" };
    for (const [name, version] of Object.entries(scripts)) {
      const filename = path.join(bin, name);
      await writeFile(filename, `#!/bin/sh\n${name === "rustup" ? `printf '%s\\n' '${path.join(bin, "rustc")}'` : `printf '%s\\n' '${version}'`}\n`);
      await chmod(filename, 0o755);
    }
    const environment = { PATH: bin };
    let injectedResolverCalls = 0;
    const tools = await captureFrontendTools(root, environment, async () => bin, async (resolverEnvironment) => {
      injectedResolverCalls += 1;
      assert.equal(resolverEnvironment, environment);
      return resolveWasmBindgenExecutable(resolverEnvironment);
    });
    assert.equal(injectedResolverCalls, 1);
    assert.equal(tools.pnpm.version, "11.19.0");
    assert.equal(tools.wasmBindgen.version, "wasm-bindgen 0.2.122");
    assert.equal(tools.wasmBindgen.executable, path.join(bin, "wasm-bindgen"));
    assert.equal(tools.wasmBindgen.executableSha256, hash(await readFile(path.join(bin, "wasm-bindgen"))));
    assert.equal(tools.binaryen.executableSha256, hash(await readFile(path.join(bin, "wasm-opt"))));
    await writeFile(path.join(bin, "wasm-opt"), "#!/bin/sh\necho 'wasm-opt version 131'\n");
    await assert.rejects(captureFrontendTools(root, environment, async () => bin), /Binaryen 版本漂移/);
  } finally { await rm(root, { recursive: true, force: true }); }
});

async function cachedBindgen(root, directoryName, version = "wasm-bindgen 0.2.122", content = directoryName) {
  const directory = path.join(root, ".cache/.wasm-pack", directoryName);
  const executable = path.join(directory, process.platform === "win32" ? "wasm-bindgen.exe" : "wasm-bindgen");
  await mkdir(directory, { recursive: true });
  await writeFile(executable, `#!/bin/sh\nprintf '%s\\n' '${version}'\n# ${content}\n`);
  await chmod(executable, 0o755);
  return executable;
}

test("wasm-bindgen PATH 缺失时从缓存解析并记录实际 executable SHA", { timeout: 10000 }, async () => {
  const root = await mkdtemp(path.join(tmpdir(), "frontend-bindgen-cache-"));
  try {
    const bin = path.join(root, "bin");
    await mkdir(bin);
    const executable = await cachedBindgen(root, "wasm-bindgen-0.2.122-aaaaaaaa");
    const resolved = await resolveWasmBindgenExecutable({ HOME: root, PATH: bin });
    assert.deepEqual(resolved, { name: "wasm-bindgen", version: "wasm-bindgen 0.2.122", executable, executableSha256: hash(await readFile(executable)) });
  } finally { await rm(root, { recursive: true, force: true }); }
});

test("wasm-bindgen 缓存版本不匹配时显式失败", { timeout: 10000 }, async () => {
  const root = await mkdtemp(path.join(tmpdir(), "frontend-bindgen-version-"));
  try {
    await cachedBindgen(root, "wasm-bindgen-0.2.121-bbbbbbbb", "wasm-bindgen 0.2.121");
    await assert.rejects(resolveWasmBindgenExecutable({ HOME: root, PATH: path.join(root, "missing") }), /版本漂移.*0\.2\.122/);
  } finally { await rm(root, { recursive: true, force: true }); }
});

test("wasm-bindgen 同版本不同 hash 显式歧义，同 hash 缓存去重", { timeout: 10000 }, async () => {
  const root = await mkdtemp(path.join(tmpdir(), "frontend-bindgen-ambiguous-"));
  try {
    const bin = path.join(root, "bin");
    await mkdir(bin);
    const environment = { HOME: root, PATH: bin };
    const first = await cachedBindgen(root, "wasm-bindgen-0.2.122-cccccccc", undefined, "same");
    await cachedBindgen(root, "wasm-bindgen-0.2.122-dddddddd", undefined, "same");
    assert.equal((await resolveWasmBindgenExecutable(environment)).executable, first);
    await cachedBindgen(root, "wasm-bindgen-0.2.122-eeeeeeee", undefined, "different");
    await assert.rejects(resolveWasmBindgenExecutable(environment), /歧义.*cccccccc.*eeeeeeee/s);
  } finally { await rm(root, { recursive: true, force: true }); }
});

test("wasm-bindgen WASM_BINDGEN 必须是绝对普通文件", { timeout: 10000 }, async () => {
  const root = await mkdtemp(path.join(tmpdir(), "frontend-bindgen-explicit-"));
  try {
    const environment = { HOME: root, PATH: path.join(root, "missing"), WASM_BINDGEN: "wasm-bindgen" };
    await assert.rejects(resolveWasmBindgenExecutable(environment), /WASM_BINDGEN.*绝对普通文件/);
    const executable = await cachedBindgen(root, "wasm-bindgen-0.2.122-ffffffff");
    assert.equal((await resolveWasmBindgenExecutable({ ...environment, WASM_BINDGEN: executable })).executable, executable);
    await assert.rejects(resolveWasmBindgenExecutable({ ...environment, WASM_BINDGEN: root }), /WASM_BINDGEN.*绝对普通文件/);
  } finally { await rm(root, { recursive: true, force: true }); }
});

test("有效收据命中并返回 dist 与 WASM/glue SHA", { timeout: 10000 }, async () => {
  const f = await fixture();
  try {
    let result;
    try { result = await verifyReusableFrontendDist(options(f)); } catch (error) { error.message += `\n${JSON.stringify({ expected: f.receipt.distFiles, actual: await captureDistFiles(f.dist) })}`; throw error; }
    assert.equal(result.source, ".tmp/libos-product-build-receipt.json");
    assert.equal(result.wasmSha256, hash(f.wasm));
    assert.equal(result.distSha256, f.receipt.distSha256 ?? result.distSha256);
  } finally { await rm(f.root, { recursive: true, force: true }); }
});

test("WASM 含额外 raw export 但公开交集匹配时可复用且只返回公开 exports", { timeout: 10000 }, async () => {
  const f = await fixture({ extraRawExport: true });
  try {
    const result = await verifyReusableFrontendDist(options(f));
    assert.equal(result.wasmSha256, hash(f.wasm));
    assert.deepEqual(result.exports, ["restore_json"]);
  } finally { await rm(f.root, { recursive: true, force: true }); }
});

test("receipt 公开导出不在实际 WASM 函数导出中时拒绝", { timeout: 10000 }, async () => {
  const f = await fixture();
  try {
    f.receipt.package.exports = ["missing_export", "restore_json"];
    await writeFile(path.join(f.root, ".tmp/libos-product-build-receipt.json"), JSON.stringify(f.receipt));
    await assert.rejects(verifyReusableFrontendDist(options(f, { readPackage: async () => f.receipt.package })), (error) => error.code === FRONTEND_DIST_GATE_RED);
  } finally { await rm(f.root, { recursive: true, force: true }); }
});

test("未显式传 jobs 时按 receipt 自身 buildArgs.jobs 校验 identity", { timeout: 10000 }, async () => {
  const f = await fixture();
  try {
    let captured;
    const result = await verifyReusableFrontendDist(options(f, { captureIdentity: async (received) => { captured = received; return identity(); } }));
    assert.equal(captured.jobs, f.receipt.identity.buildArgs.jobs);
    assert.equal(result.distSha256, f.receipt.distSha256);
  } finally { await rm(f.root, { recursive: true, force: true }); }
});

test("源码 identity 漂移与未知文件精确分类为 MISS", { timeout: 10000 }, async () => {
  for (const [mutate, captureIdentity] of [
    [async (f) => { await writeFile(path.join(f.root, "apps/web/src/main.ts"), "drift"); return { captureIdentity: async () => ({ ...identity(), rows: [{ path: "apps/web/src/main.ts", bytes: 5, sha256: hash("drift") }] }) }; }, undefined],
    [async (f) => {
      const changed = targetLibraries();
      changed.targets[1].treeSha256 = hash("drifted wasm libs");
      return { captureIdentity: async () => ({ ...identity(), targetLibraries: changed }) };
    }, undefined],
    [async (f) => { await writeFile(path.join(f.dist, "unknown.txt"), "unknown"); return {}; }, undefined],
  ]) {
    const f = await fixture();
    try {
      const extra = await mutate(f);
      await assert.rejects(verifyReusableFrontendDist(options(f, extra)), (error) => error.code === FRONTEND_DIST_REUSE_MISS);
    } finally { await rm(f.root, { recursive: true, force: true }); }
  }
});

test("dist WASM/bundle 漂移精确分类为 GATE_RED", { timeout: 10000 }, async () => {
  for (const relative of ["assets/web_wasm_bg-abc123.wasm", "assets/worker-abc123.js"]) {
    const f = await fixture();
    try {
      await writeFile(path.join(f.dist, relative), "tampered");
      await assert.rejects(verifyReusableFrontendDist(options(f)), (error) => error.code === FRONTEND_DIST_GATE_RED, relative);
    } finally { await rm(f.root, { recursive: true, force: true }); }
  }
});

test("package 漂移与 release/shared 门禁失败均拒绝", { timeout: 10000 }, async () => {
  for (const extra of [
    { verifyRelease: async () => { throw new Error("release gate red"); } },
    { verifyShared: async () => { throw new Error("shared memory gate red"); } },
  ]) {
    const f = await fixture();
    try { await assert.rejects(verifyReusableFrontendDist(options(f, extra)), /package|release gate|shared memory gate/); }
    finally { await rm(f.root, { recursive: true, force: true }); }
  }
  const f = await fixture();
  try { await assert.rejects(verifyReusableFrontendDist(options(f, { readPackage: async () => ({ ...f.receipt.package, glueSha256: "0".repeat(64) }) })), /package/); }
  finally { await rm(f.root, { recursive: true, force: true }); }
});

test("symlink/hardlink、环境重定向和非固定 dist 均拒绝", { timeout: 10000 }, async () => {
  for (const mutate of [
    async (f) => { await rm(path.join(f.dist, "index.html")); await symlink(path.join(f.pkg, "web_wasm.js"), path.join(f.dist, "index.html")); },
    async (f) => { await rm(path.join(f.dist, "index.html")); await link(path.join(f.dist, "assets/worker-abc123.js"), path.join(f.dist, "index.html")); },
  ]) {
    const f = await fixture();
    try { await mutate(f); await assert.rejects(verifyReusableFrontendDist(options(f)), /symbolic|hardlink|alias/i); }
    finally { await rm(f.root, { recursive: true, force: true }); }
  }
  const f = await fixture();
  try {
    await assert.rejects(verifyReusableFrontendDist(options(f, { distDirectory: path.join(f.root, "elsewhere") })), /apps\/web\/dist/);
    const previous = process.env.STOCK_GAME_WASM_PKG;
    process.env.STOCK_GAME_WASM_PKG = f.pkg;
    try { await assert.rejects(verifyReusableFrontendDist(options(f)), /STOCK_GAME_WASM_PKG/); }
    finally { if (previous === undefined) delete process.env.STOCK_GAME_WASM_PKG; else process.env.STOCK_GAME_WASM_PKG = previous; }
  } finally { await rm(f.root, { recursive: true, force: true }); }
});

test("dist WASM/glue 与 receipt.package 实际产物绑定，篡改后同步白名单仍为门禁红", { timeout: 10000 }, async () => {
  const f = await fixture();
  try {
    const changed = Buffer.from("tampered but receipt refreshed");
    await writeFile(path.join(f.dist, "assets/web_wasm_bg-abc123.wasm"), changed);
    f.receipt.distFiles = await captureDistFiles(f.dist);
    f.receipt.distSha256 = hash(`${JSON.stringify(f.receipt.distFiles, null, 2)}\n`);
    await writeFile(path.join(f.root, ".tmp/libos-product-build-receipt.json"), JSON.stringify(f.receipt));
    await assert.rejects(verifyReusableFrontendDist(options(f)), (error) => error.code === "FRONTEND_DIST_GATE_RED");
    await writeFile(path.join(f.dist, "assets/web_wasm_bg-abc123.wasm"), f.wasm);
    await writeFile(path.join(f.dist, "assets/worker-abc123.js"), 'const url=new URL(`/assets/web_wasm_bg-abc123.wasm`,import.meta.url);const memory=new WebAssembly.Memory({initial:1,maximum:32768,shared:false});export{restore_json}from"./shared.js";');
    f.receipt.distFiles = await captureDistFiles(f.dist);
    f.receipt.distSha256 = hash(`${JSON.stringify(f.receipt.distFiles, null, 2)}\n`);
    await writeFile(path.join(f.root, ".tmp/libos-product-build-receipt.json"), JSON.stringify(f.receipt));
    await assert.rejects(verifyReusableFrontendDist(options(f)), (error) => error.code === "FRONTEND_DIST_GATE_RED");
  } finally { await rm(f.root, { recursive: true, force: true }); }
});

test("bundled worker 必须同时引用精确 WASM、包含全部 exports 与 shared memory", { timeout: 10000 }, async () => {
  const valid = 'const url=new URL(`/assets/web_wasm_bg-abc123.wasm`,import.meta.url);const memory=new WebAssembly.Memory({initial:1,maximum:32768,shared:true});export{restore_json}from"./shared.js";';
  for (const bundle of [
    valid.replace("/assets/web_wasm_bg-abc123.wasm", "/assets/other.wasm"),
    valid.replace("restore_json", "missing_export"),
    valid.replace("const memory=new WebAssembly.Memory({initial:1,maximum:32768,shared:true});", ""),
    valid.replace("shared:true", "shared:false"),
    valid.replace("maximum:32768", "maximum:32769"),
  ]) {
    const f = await fixture();
    try {
      await writeFile(path.join(f.dist, "assets/worker-abc123.js"), bundle);
      f.receipt.distFiles = await captureDistFiles(f.dist);
      f.receipt.distSha256 = hash(`${JSON.stringify(f.receipt.distFiles, null, 2)}\n`);
      await writeFile(path.join(f.root, ".tmp/libos-product-build-receipt.json"), JSON.stringify(f.receipt));
      await assert.rejects(verifyReusableFrontendDist(options(f)), (error) => error.code === FRONTEND_DIST_GATE_RED);
    } finally { await rm(f.root, { recursive: true, force: true }); }
  }
});

test("bundled worker 拒绝错误目录 WASM、export 子串与分离 shared 标志", { timeout: 10000 }, async (t) => {
  const valid = 'const url=new URL(`/assets/web_wasm_bg-abc123.wasm`,import.meta.url);const memory=new WebAssembly.Memory({initial:1,maximum:32768,shared:true});export{restore_json}from"./shared.js";';
  const negatives = [
    ["错误目录 WASM 引用", valid.replace("/assets/web_wasm_bg-abc123.wasm", "./nested/web_wasm_bg-abc123.wasm")],
    ["export 子串", valid.replace("restore_json", "restore_json_extra")],
    ["shared 标志分离", valid.replace("new WebAssembly.Memory({initial:1,maximum:32768,shared:true})", "new WebAssembly.Memory({initial:1,maximum:32768});const unrelated={shared:true}")],
  ];
  for (const [name, bundle] of negatives) {
    await t.test(name, async () => {
      const f = await fixture();
      try {
        await writeFile(path.join(f.dist, "assets/worker-abc123.js"), bundle);
        f.receipt.distFiles = await captureDistFiles(f.dist);
        f.receipt.distSha256 = hash(`${JSON.stringify(f.receipt.distFiles, null, 2)}\n`);
        await writeFile(path.join(f.root, ".tmp/libos-product-build-receipt.json"), JSON.stringify(f.receipt));
        await assert.rejects(verifyReusableFrontendDist(options(f)), (error) => error.code === FRONTEND_DIST_GATE_RED);
      } finally { await rm(f.root, { recursive: true, force: true }); }
    });
  }
});

test("dist 无读档清单也必须只包含一份 WASM", { timeout: 10000 }, async () => {
  for (const mutate of [
    async (f) => { await mkdir(path.join(f.dist, "other")); await writeFile(path.join(f.dist, "other/web_wasm_bg.wasm"), f.wasm); },
    async (f) => writeFile(path.join(f.dist, "other_web_wasm_bg.wasm"), f.wasm),
  ]) {
    const f = await fixture();
    try {
      await mutate(f);
      f.receipt.distFiles = await captureDistFiles(f.dist);
      f.receipt.distSha256 = hash(`${JSON.stringify(f.receipt.distFiles, null, 2)}\n`);
      await writeFile(path.join(f.root, ".tmp/libos-product-build-receipt.json"), JSON.stringify(f.receipt));
      await assert.rejects(verifyReusableFrontendDist(options(f)), (error) => error.code === "FRONTEND_DIST_GATE_RED");
    } finally { await rm(f.root, { recursive: true, force: true }); }
  }
});

test("无收据为 MISS，release/shared 红为 GATE_RED", { timeout: 10000 }, async () => {
  const f = await fixture();
  try {
    await rm(path.join(f.root, ".tmp/libos-product-build-receipt.json"));
    await assert.rejects(verifyReusableFrontendDist(options(f)), (error) => error.code === "FRONTEND_DIST_REUSE_MISS");
    for (const extra of [{ verifyRelease: async () => { throw new Error("release red"); } }, { verifyShared: async () => { throw new Error("shared red"); } }]) {
      const g = await fixture();
      try { await assert.rejects(verifyReusableFrontendDist(options(g, extra)), (error) => error.code === "FRONTEND_DIST_GATE_RED"); }
      finally { await rm(g.root, { recursive: true, force: true }); }
    }
  } finally { await rm(f.root, { recursive: true, force: true }); }
});

test("收据 identity 工具、buildArgs、environment、metadata 与文件行拒绝畸形嵌套 schema", { timeout: 10000 }, async () => {
  const mutations = [
    (r) => { r.identity.tools.node.extra = true; },
    (r) => { r.identity.tools.pnpm.executable = "relative/pnpm"; },
    (r) => { r.identity.tools.rustc.executableSha256 = "bad"; },
    (r) => { r.identity.buildArgs.jobs = "4"; },
    (r) => { r.identity.buildArgs.extra = null; },
    (r) => { r.identity.environment.extra = "x"; },
    (r) => { r.identity.environment.CARGO_BUILD_JOBS = 4; },
    (r) => { r.identity.environment.RUSTC_WRAPPER.extra = "x"; },
    (r) => { r.identity.environment.RUSTC_WRAPPER.ambientContentSha256 = "bad"; },
    (r) => { r.identity.rows[0].extra = true; },
    (r) => { r.identity.rows[0].bytes = "6"; },
    (r) => { r.identity.sysrootPatches.push({ path: "patch", bytes: 1, sha256: hash("x"), extra: true }); },
    (r) => { r.identity.targetLibraries.targets[0].treeSha256 = "bad"; },
    (r) => { r.identity.targetLibraries.targets[0].path = "relative"; },
    (r) => { r.identity.targetLibraries.targets[0].triple = "wasm32-unknown-unknown"; },
    (r) => { r.identity.targetLibraries.extra = true; },
    (r) => { r.distFiles[0].extra = true; },
    (r) => { r.package.provenance.extra = true; },
    (r) => { delete r.package.provenance.buildConfig; },
    (r) => { r.package.provenance.buildConfig.extra = true; },
    (r) => { r.package.provenance.buildConfig.panic = "other"; },
    (r) => { r.package.provenance.buildConfig.wasmPackNoOpt = 1; },
    (r) => { r.package.capability.exports.push(1); },
    (r) => { r.package.extra = true; },
  ];
  for (const mutate of mutations) {
    const f = await fixture();
    try {
      mutate(f.receipt);
      f.receipt.identitySha256 = frontendIdentitySha256(f.receipt.identity);
      f.receipt.distSha256 = hash(`${JSON.stringify(f.receipt.distFiles, null, 2)}\n`);
      await writeFile(path.join(f.root, ".tmp/libos-product-build-receipt.json"), JSON.stringify(f.receipt));
      await assert.rejects(verifyReusableFrontendDist(options(f)), (error) => error.code === "FRONTEND_DIST_REUSE_MISS");
    } finally { await rm(f.root, { recursive: true, force: true }); }
  }
});

test("corepack 模式记录实际 corepack 可执行文件、pnpm 版本与 corepack SHA", { timeout: 10000 }, async () => {
  const root = await mkdtemp(path.join(tmpdir(), "frontend-corepack-"));
  const bin = path.join(root, "bin");
  await mkdir(bin);
  try {
    await writeFile(path.join(root, "package.json"), JSON.stringify({ packageManager: "pnpm@11.19.0" }));
    const scripts = { corepack: "11.19.0", "wasm-pack": "wasm-pack 0.13.1", "wasm-bindgen": "wasm-bindgen 0.2.122", rustc: "rustc 1.99.0-nightly", rustup: "", "wasm-opt": "wasm-opt version 132" };
    for (const [name, version] of Object.entries(scripts)) {
      const filename = path.join(bin, name);
      await writeFile(filename, `#!/bin/sh\n${name === "rustup" ? `printf '%s\\n' '${path.join(bin, "rustc")}'` : `printf '%s\\n' '${version}'`}\n`);
      await chmod(filename, 0o755);
    }
    const tools = await captureFrontendTools(root, { PATH: bin }, async () => bin, async () => resolveWasmBindgenExecutable({ PATH: path.join(root, "missing"), WASM_BINDGEN: path.join(bin, "wasm-bindgen") }), "corepack");
    assert.deepEqual(tools.pnpm, { name: "corepack pnpm", version: "11.19.0", executable: path.join(bin, "corepack"), executableSha256: hash(await readFile(path.join(bin, "corepack"))) });
    // Node 发行包中的 corepack 通常是指向实际脚本的符号链接。
    const script = path.join(bin, "corepack.js");
    await rename(path.join(bin, "corepack"), script);
    await symlink(script, path.join(bin, "corepack"));
    const linked = await captureFrontendTools(root, { PATH: bin }, async () => bin, async () => tools.wasmBindgen, "corepack");
    assert.deepEqual(linked.pnpm, { ...tools.pnpm, executable: script });
  } finally { await rm(root, { recursive: true, force: true }); }
});
