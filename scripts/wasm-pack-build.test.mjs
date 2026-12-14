import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { copyFile, link, mkdir, mkdtemp, readFile, rm, symlink, writeFile } from "node:fs/promises";
import path from "node:path";
import { test } from "node:test";

async function fixture(run) {
  const scratch = path.resolve(import.meta.dirname, "../.tmp");
  await mkdir(scratch, { recursive: true });
  const root = await mkdtemp(path.join(scratch, "w0l-license-"));
  try {
    await mkdir(path.join(root, "apps/web-wasm"), { recursive: true });
    await writeFile(path.join(root, "apps/web-wasm/Cargo.toml"), '[package]\nlicense-file = "../../LICENSE"\n[dependencies]\nwasm-bindgen = "=0.2.122"\n');
    await writeFile(path.join(root, "LICENSE"), "MIT fixture license\n");
    for (const relative of ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".cargo/config.toml", "apps/web-wasm/.cargo/config.toml", "apps/web-wasm/src/lib.rs", "packages/engine/Cargo.toml", "packages/engine/src/lib.rs", "packages/libos/Cargo.toml", "packages/libos/src/lib.rs"]) {
      const filename = path.join(root, relative);
      await mkdir(path.dirname(filename), { recursive: true });
      await writeFile(filename, "// fixture\n");
    }
    await writeFile(path.join(root, "Cargo.lock"), '[[package]]\nname = "wasm-bindgen"\nversion = "0.2.122"\n');
    await run(root);
  } finally { await rm(root, { recursive: true, force: true }); }
}

const command = (root, outDir) => ({ command: "wasm-pack", args: ["build", "apps/web-wasm", "--target", "web", "--release", "--out-dir", outDir], cwd: root, env: { CARGO_BUILD_JOBS: "4", RUSTUP_TOOLCHAIN: "nightly-2026-09-05" } });
const bindgenIdentity = (root) => ({ name: "wasm-bindgen", version: "wasm-bindgen 0.2.122", executable: path.join(root, "cache/wasm-bindgen-c97badb92cad7f7c/wasm-bindgen"), executableSha256: "a".repeat(64) });
const resolveBindgenFixture = (root) => async () => bindgenIdentity(root);
const api = async () => {
  const implementation = await import("./wasm-pack-build.mjs");
  return { ...implementation, executeWasmPackBuild: (root, command, runner, resolveWasmBindgen = resolveBindgenFixture(root)) => implementation.executeWasmPackBuild(root, command, runner, resolveWasmBindgen) };
};

function wasmPackageFixture(omit) {
  const names = ["prepare_session_replacement", "fence_session_replacement", "commit_session_replacement", "market_publisher_bind", "market_publisher_hold", "market_publisher_start", "market_publisher_flushed", "market_archive_attach", "market_archive_detach", "market_archive_latest", "market_archive_cold", "market_archive_receipt", "market_archive_failed", "market_archive_finish", "market_archive_tombstone", "market_archive_bind_tombstone", "market_archive_signal", "market_archive_take", "market_archive_write_result", "market_archive_release", "restore_json", "facade_slot_init_for_restore_json", "restore_prepared", "clear_prepared_restore", "world_runtime_abi_version", "init_wasm_wait", "wasm_wait_abort_layout", "shutdown_session", "start_wasm_reclaimer", "close_wasm_reclaimer", "wasm_tombstone_bind_ingress", "wasm_tombstone_bind_publisher", "market_publisher_signal", "market_publisher_take", "market_publisher_resume", "market_publisher_ack", "market_publisher_release", "market_runner_enable", "market_runner_set_running", "market_runner_set_speed", "market_runner_set_pause", "market_runner_turn", "market_runner_speed_metrics", "market_runner_step_once", "market_runner_flush_runtime_sync", "market_runner_end_civil", "market_runner_observer_baseline", "market_runner_control_signal", "market_runner_command_consumed", "wasm_tombstone_init_primary", "wasm_wait_death_layout"].filter((name) => name !== omit);
  const uleb = (value) => { const bytes = []; do { let byte = value & 0x7f; value >>>= 7; if (value !== 0) byte |= 0x80; bytes.push(byte); } while (value !== 0); return bytes; };
  const section = (id, payload) => [id, ...uleb(payload.length), ...payload];
  const type = section(1, [1, 0x60, 0, 0]);
  const functions = section(3, [names.length, ...names.map(() => 0)]);
  const exports = section(7, [names.length, ...names.flatMap((name, index) => [...uleb(Buffer.byteLength(name)), ...Buffer.from(name), 0, index])]);
  const code = section(10, [names.length, ...names.flatMap(() => [2, 0, 0x0b])]);
  return { wasm: Buffer.from([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0, ...type, ...functions, ...exports, ...code]), glue: `export function ${names.join("() {}\nexport function ")}() {}\n` };
}


test("锁文件与固定 CLI 版本不符时终止构建", async () => fixture(async (root) => {
  await writeFile(path.join(root, "Cargo.lock"), '[[package]]\nname = "wasm-bindgen"\nversion = "0.2.93"\n');
  const { executeWasmPackBuild } = await api();
  await assert.rejects(executeWasmPackBuild(root, command(root, "pkg"), assert.fail), /exact wasm-bindgen/);
}));

test("wasm-pack 默认注入 no-install，并将锁定的 wasm-bindgen 目录前置到 PATH", { timeout: 10000 }, async () => fixture(async (root) => {
  const { executeWasmPackBuild } = await api();
  const build = command(root, path.join(root, "safe/wasm/pkg"));
  const originalPath = ["/original/bin", "/usr/bin"].join(path.delimiter);
  build.env.PATH = originalPath;
  build.args.push("--features", "simulation-diagnostics");
  const identity = bindgenIdentity(root);
  let resolverCalls = 0;
  let runnerCalls = 0;
  await executeWasmPackBuild(root, build, async (received) => {
    runnerCalls += 1;
    assert.equal(received, build);
    assert.deepEqual(received.args.slice(0, 4), ["build", "--mode", "no-install", "apps/web-wasm"]);
    assert.ok(received.args.indexOf("--mode") < received.args.indexOf("--features"));
    assert.equal(received.args.filter((arg) => arg === "--mode").length, 1);
    assert.equal(received.env.WASM_BINDGEN, identity.executable);
    assert.equal(received.env.PATH, `${path.dirname(identity.executable)}${path.delimiter}${originalPath}`);
  }, async (environment) => {
    resolverCalls += 1;
    assert.equal(environment.PATH, originalPath);
    return identity;
  });
  assert.equal(resolverCalls, 1);
  assert.equal(runnerCalls, 1);
}));

for (const modeArgs of [["--mode", "no-install"], ["--mode=no-install"]]) {
  test(`wasm-pack 接受调用方已有的 ${modeArgs.join(" ")} 且不重复注入`, { timeout: 10000 }, async () => fixture(async (root) => {
    const { executeWasmPackBuild } = await api();
    const build = command(root, path.join(root, "safe/wasm/pkg"));
    build.args.push(...modeArgs, "--features", "simulation-diagnostics");
    await executeWasmPackBuild(root, build, async (received) => {
      assert.equal(received.args.filter((arg) => arg === "--mode" || arg === "--mode=no-install").length, 1);
      assert.ok(received.args.indexOf("--mode") < received.args.indexOf("--features"));
      assert.equal(received.args[received.args.indexOf("--mode") + 1], "no-install");
    });
  }));
}

for (const modeArgs of [["--mode", "normal"], ["--mode=normal"], ["--mode"]]) {
  test(`wasm-pack 显式拒绝冲突或缺失的 mode：${modeArgs.join(" ")}`, { timeout: 10000 }, async () => fixture(async (root) => {
    const { executeWasmPackBuild } = await api();
    const build = command(root, path.join(root, "safe/wasm/pkg"));
    build.args.push(...modeArgs);
    let resolverCalls = 0;
    let runnerCalls = 0;
    await assert.rejects(executeWasmPackBuild(root, build, async () => { runnerCalls += 1; }, async () => {
      resolverCalls += 1;
      return bindgenIdentity(root);
    }), /--mode.*no-install/);
    assert.equal(resolverCalls, 0);
    assert.equal(runnerCalls, 0);
  }));
}

test("wasm-bindgen resolver 失败时不调用构建", { timeout: 10000 }, async () => fixture(async (root) => {
  const { executeWasmPackBuild } = await api();
  const failure = new Error("resolver fixture failed");
  let runnerCalls = 0;
  await assert.rejects(executeWasmPackBuild(root, command(root, path.join(root, "safe/wasm/pkg")), async () => { runnerCalls += 1; }, async () => { throw failure; }), (error) => error === failure);
  assert.equal(runnerCalls, 0);
}));

for (const invalid of [
  { ...bindgenIdentity("/fixture"), version: "wasm-bindgen 0.2.121" },
  { ...bindgenIdentity("/fixture"), executable: "relative/wasm-bindgen" },
  { ...bindgenIdentity("/fixture"), executableSha256: "not-a-sha256" },
  { ...bindgenIdentity("/fixture"), name: "other-tool" },
]) {
  test(`wasm-pack 拒绝无效 resolver 身份：${invalid.name}/${invalid.version}/${invalid.executable}`, { timeout: 10000 }, async () => fixture(async (root) => {
    const { executeWasmPackBuild } = await api();
    let runnerCalls = 0;
    await assert.rejects(executeWasmPackBuild(root, command(root, path.join(root, "safe/wasm/pkg")), async () => { runnerCalls += 1; }, async () => invalid), /wasm-bindgen/);
    assert.equal(runnerCalls, 0);
  }));
}

test("成功的默认 release wasm-pack 构建生成精确绑定实际 pkg bytes 的共享 metadata", { timeout: 10000 }, async () => fixture(async (root) => {
  const { executeWasmPackBuild } = await api();
  const outDir = path.join(root, "safe/wasm/pkg");
  const build = command(root, outDir);
  build.env.RUSTUP_TOOLCHAIN = "nightly-2026-09-05";
  const { wasm, glue } = wasmPackageFixture();
  await executeWasmPackBuild(root, build, async () => {
    await mkdir(outDir, { recursive: true });
    await writeFile(path.join(outDir, "web_wasm_bg.wasm"), wasm);
    await writeFile(path.join(outDir, "web_wasm.js"), glue);
  });
  const provenanceBytes = await readFile(path.join(outDir, "wasm-build-provenance.json"));
  const capabilityBytes = await readFile(path.join(outDir, "verified-restore-capability.json"));
  const provenance = JSON.parse(provenanceBytes);
  const capability = JSON.parse(capabilityBytes);
  assert.deepEqual(Object.keys(provenance), ["kind", "sourceSha256", "wasmSha256", "glueSha256", "profile", "toolchain", "buildConfig"]);
  // 显式 abort/1 的 producer 行为见 scripts/wasm-package-capability.test.mjs:153 的「producer 显式记录 command.env 的 panic 与 no-opt 配置」。
  assert.deepEqual(provenance.buildConfig, { panic: "unwind", wasmPackNoOpt: null });
  assert.deepEqual(Object.keys(capability), ["kind", "wasmSha256", "glueSha256", "sourceSha256", "buildManifestSha256", "exports"]);
  assert.equal(provenance.kind, "wasm-build-provenance");
  assert.equal(provenance.profile, "release");
  assert.equal(provenance.toolchain, build.env.RUSTUP_TOOLCHAIN);
  assert.equal(capability.kind, "verified-package");
  assert.equal(capability.buildManifestSha256, createHash("sha256").update(provenanceBytes).digest("hex"));
  assert.equal(capability.wasmSha256, createHash("sha256").update(wasm).digest("hex"));
  assert.equal(capability.glueSha256, createHash("sha256").update(glue).digest("hex"));
  assert.deepEqual(capability.exports, WebAssembly.Module.exports(new WebAssembly.Module(wasm)).map(({ name }) => name).sort());
  assert.ok(provenanceBytes.toString("utf8").endsWith("\n"));
  assert.ok(capabilityBytes.toString("utf8").endsWith("\n"));
}));

for (const missing of ["wasm_wait_death_layout", "wasm_tombstone_init_primary", "wasm_tombstone_bind_ingress", "market_runner_flush_runtime_sync"]) {
  test(`release 缺少必需的 World 导出 ${missing} 时拒绝发布 metadata`, { timeout: 10000 }, async () => fixture(async (root) => {
    const { executeWasmPackBuild } = await api();
    const outDir = path.join(root, "safe/wasm/pkg");
    const { wasm, glue } = wasmPackageFixture(missing);
    await assert.rejects(executeWasmPackBuild(root, command(root, outDir), async () => {
      await mkdir(outDir, { recursive: true });
      await writeFile(path.join(outDir, "web_wasm_bg.wasm"), wasm);
      await writeFile(path.join(outDir, "web_wasm.js"), glue);
    }), new RegExp(`lack required public function ${missing}`));
    for (const name of ["wasm-build-provenance.json", "verified-restore-capability.json"]) {
      await assert.rejects(readFile(path.join(outDir, name)), { code: "ENOENT" });
    }
  }));
}

test("wasm-pack 构建显式补齐并验证实际 pkg/LICENSE", { timeout: 10000 }, async () => fixture(async (root) => {
  const { executeWasmPackBuild } = await api();
  for (const relative of [false, true]) {
    const outDir = path.join(root, relative ? "relative/wasm/pkg" : "absolute/wasm/pkg");
    const build = command(root, relative ? path.relative(path.join(root, "apps/web-wasm"), outDir) : outDir);
    let calls = 0;
    await executeWasmPackBuild(root, build, async (received) => {
      calls += 1;
      assert.equal(received, build);
      // 复刻 wasm-pack 输出与 LICENSE 行为，证明 metadata 来自实际 pkg files。
      const { wasm, glue } = wasmPackageFixture();
      await writeFile(path.join(outDir, "web_wasm_bg.wasm"), wasm);
      await writeFile(path.join(outDir, "web_wasm.js"), glue);
      await copyFile(path.join(root, "LICENSE"), path.resolve(outDir, "../../LICENSE"));
    });
    assert.equal(calls, 1);
    assert.deepEqual(await readFile(path.join(outDir, "LICENSE")), await readFile(path.join(root, "LICENSE")));
  }
}));

for (const kind of ["absolute", "relative", "symlink-chain", "hardlink", "pkg-symlink", "pkg-hardlink"]) {
  test(`wasm-pack 在执行前拒绝 LICENSE 同文件别名：${kind}`, { timeout: 10000, skip: process.platform === "win32" && kind.includes("symlink") }, async () => fixture(async (root) => {
    const { executeWasmPackBuild } = await api();
    const source = path.join(root, "LICENSE");
    const outDir = path.join(root, kind === "absolute" || kind === "relative" ? ".tmp/pkg" : "safe/wasm/pkg");
    await mkdir(outDir, { recursive: true });
    const target = path.resolve(outDir, kind.startsWith("pkg-") ? "LICENSE" : "../../LICENSE");
    if (kind.includes("symlink")) {
      await symlink(source, path.join(root, "license-link"));
      await symlink(path.join(root, "license-link"), target);
    } else if (kind.includes("hardlink")) await link(source, target);
    const argument = kind === "relative" ? path.relative(path.join(root, "apps/web-wasm"), outDir) : outDir;
    await assert.rejects(executeWasmPackBuild(root, command(root, argument), async () => assert.fail("unsafe wasm-pack was invoked")), /LICENSE.*alias/i);
    assert.equal(await readFile(source, "utf8"), "MIT fixture license\n");
  }));
}

for (const change of ["missing-before", "empty-before", "changed-after", "empty-after", "missing-after", "changed-failure"]) {
  test(`LICENSE 源完整性失败阻断构建：${change}`, { timeout: 10000 }, async () => fixture(async (root) => {
    const { executeWasmPackBuild } = await api();
    const source = path.join(root, "LICENSE");
    if (change === "missing-before") await rm(source);
    if (change === "empty-before") await writeFile(source, "");
    const outDir = path.join(root, "safe/wasm/pkg");
    let calls = 0;
    await assert.rejects(executeWasmPackBuild(root, command(root, outDir), async () => {
      calls += 1;
      if (change.startsWith("missing")) await rm(source);
      else await writeFile(source, change === "empty-after" ? "" : "mutated license");
      if (change === "changed-failure") throw new Error("compiler exit 9");
    }), /LICENSE/);
    assert.equal(calls, change.endsWith("before") ? 0 : 1);
    await assert.rejects(readFile(path.join(outDir, "LICENSE")), { code: "ENOENT" });
  }));
}

test("wasm-pack 失败保留错误且不发布 pkg/LICENSE", { timeout: 10000 }, async () => fixture(async (root) => {
  const { executeWasmPackBuild } = await api();
  const outDir = path.join(root, "safe/wasm/pkg");
  await assert.rejects(executeWasmPackBuild(root, command(root, outDir), async () => { throw new Error("compiler exit 9"); }), /compiler exit 9/);
  await assert.rejects(readFile(path.join(outDir, "LICENSE")), { code: "ENOENT" });
}));

test("构建后产生的 LICENSE 别名在显式 copy 前被拒绝", { timeout: 10000 }, async () => fixture(async (root) => {
  const { executeWasmPackBuild } = await api();
  const outDir = path.join(root, "safe/wasm/pkg");
  await assert.rejects(executeWasmPackBuild(root, command(root, outDir), async () => {
    await link(path.join(root, "LICENSE"), path.join(outDir, "LICENSE"));
  }), /LICENSE.*alias/i);
  assert.equal(await readFile(path.join(root, "LICENSE"), "utf8"), "MIT fixture license\n");
}));

test("out-dir 的目录符号链也不能把 wasm-pack LICENSE 指向源文件", { timeout: 10000, skip: process.platform === "win32" }, async () => fixture(async (root) => {
  const { executeWasmPackBuild } = await api();
  await symlink(root, path.join(root, "redirect"), "dir");
  const outDir = path.join(root, "redirect/.tmp/pkg");
  await assert.rejects(executeWasmPackBuild(root, command(root, outDir), async () => assert.fail("unsafe wasm-pack was invoked")), /LICENSE.*alias/i);
  assert.equal(await readFile(path.join(root, "LICENSE"), "utf8"), "MIT fixture license\n");
}));

test("构建替换同内容源文件后仍拒绝新 inode 的 pkg hardlink 别名", { timeout: 10000 }, async () => fixture(async (root) => {
  const { executeWasmPackBuild } = await api();
  const outDir = path.join(root, "safe/wasm/pkg");
  const source = path.join(root, "LICENSE");
  await assert.rejects(executeWasmPackBuild(root, command(root, outDir), async () => {
    // 保留旧 inode，避免文件系统在重建 source 时立即复用它。
    await link(source, path.join(root, "old-license"));
    await rm(source);
    await writeFile(source, "MIT fixture license\n");
    await link(source, path.join(outDir, "LICENSE"));
  }), /LICENSE.*alias/i);
  assert.equal(await readFile(source, "utf8"), "MIT fixture license\n");
}));

test("out-dir 本身是目录符号链时按真实父目录检查 alias", { timeout: 10000, skip: process.platform === "win32" }, async () => fixture(async (root) => {
  const { executeWasmPackBuild } = await api();
  await mkdir(path.join(root, ".tmp/pkg"), { recursive: true });
  await mkdir(path.join(root, "safe/wasm"), { recursive: true });
  await symlink(path.join(root, ".tmp/pkg"), path.join(root, "out-link"), "dir");
  const outDir = path.join(root, "safe/wasm/pkg");
  await symlink(path.join(root, "out-link"), outDir, "dir");
  await assert.rejects(executeWasmPackBuild(root, command(root, outDir), async () => assert.fail("unsafe wasm-pack was invoked")), /LICENSE.*alias/i);
  assert.equal(await readFile(path.join(root, "LICENSE"), "utf8"), "MIT fixture license\n");
}));

test("畸形源 LICENSE 目录在执行前显式拒绝", { timeout: 10000 }, async () => fixture(async (root) => {
  const { executeWasmPackBuild } = await api();
  await rm(path.join(root, "LICENSE"));
  await mkdir(path.join(root, "LICENSE"));
  await assert.rejects(executeWasmPackBuild(root, command(root, path.join(root, "safe/wasm/pkg")), async () => assert.fail("invalid source was accepted")), /LICENSE.*non-empty regular/);
}));

test("畸形产物 LICENSE 目录阻断成功返回且不损坏源", { timeout: 10000 }, async () => fixture(async (root) => {
  const { executeWasmPackBuild } = await api();
  const outDir = path.join(root, "safe/wasm/pkg");
  await assert.rejects(executeWasmPackBuild(root, command(root, outDir), async () => {
    await mkdir(path.join(outDir, "LICENSE"));
  }), /LICENSE/);
  assert.equal(await readFile(path.join(root, "LICENSE"), "utf8"), "MIT fixture license\n");
}));

test("wasm-pack 部分产物失败不会补发 LICENSE", { timeout: 10000 }, async () => fixture(async (root) => {
  const { executeWasmPackBuild } = await api();
  const outDir = path.join(root, "safe/wasm/pkg");
  await assert.rejects(executeWasmPackBuild(root, command(root, outDir), async () => {
    await writeFile(path.join(outDir, "partial.js"), "incomplete");
    throw new Error("compiler partial failure");
  }), /compiler partial failure/);
  assert.equal(await readFile(path.join(outDir, "partial.js"), "utf8"), "incomplete");
  await assert.rejects(readFile(path.join(outDir, "LICENSE")), { code: "ENOENT" });
}));

test("LICENSE gate 拒绝已漂移的 manifest 或非预期 wasm-pack 参数", { timeout: 10000 }, async () => fixture(async (root) => {
  const { executeWasmPackBuild } = await api();
  const build = command(root, path.join(root, "safe/wasm/pkg"));
  const runner = async () => assert.fail("invalid command was invoked");
  for (const invalid of [
    { ...build, command: "cargo" },
    { ...build, cwd: path.join(root, "apps/web-wasm") },
    { ...build, args: ["build", "other-crate", "--out-dir", "pkg"] },
    { ...build, args: ["build", "apps/web-wasm"] },
    { ...build, args: [...build.args, "--out-dir", "other"] },
  ]) await assert.rejects(executeWasmPackBuild(root, invalid, runner), /LICENSE gate/);
  await writeFile(path.join(root, "apps/web-wasm/Cargo.toml"), '[package]\nlicense = "MIT"\n');
  await assert.rejects(executeWasmPackBuild(root, build, runner), /LICENSE gate.*license-file/);
}));

for (const content of ["", "wrong previous license"]) {
  test(`wasm-pack 产生的${content.length === 0 ? "空" : "错误"} pkg/LICENSE 被显式纠正`, { timeout: 10000 }, async () => fixture(async (root) => {
    const { executeWasmPackBuild } = await api();
    const outDir = path.join(root, "safe/wasm/pkg");
    await executeWasmPackBuild(root, command(root, outDir), async () => {
      const { wasm, glue } = wasmPackageFixture();
      await writeFile(path.join(outDir, "web_wasm_bg.wasm"), wasm);
      await writeFile(path.join(outDir, "web_wasm.js"), glue);
      await writeFile(path.join(outDir, "LICENSE"), content);
    });
    assert.deepEqual(await readFile(path.join(outDir, "LICENSE")), await readFile(path.join(root, "LICENSE")));
  }));
}

test("编译失败同时源 LICENSE 被修改时保留两项原始错误", { timeout: 10000 }, async () => fixture(async (root) => {
  const { executeWasmPackBuild } = await api();
  const compilerError = new Error("compiler exit 9");
  await assert.rejects(executeWasmPackBuild(root, command(root, path.join(root, "safe/wasm/pkg")), async () => {
    await writeFile(path.join(root, "LICENSE"), "changed");
    throw compilerError;
  }), (error) => {
    assert.ok(error instanceof AggregateError);
    assert.equal(error.errors.length, 2);
    assert.equal(error.errors[0], compilerError);
    assert.match(error.errors[1].message, /LICENSE source changed/);
    return true;
  });
}));

for (const targetKind of ["package", "wasm-pack"]) {
  for (const linkKind of ["symlink", "hardlink", "dangling-symlink"]) {
    test(`拒绝 ${targetKind} LICENSE 的非源 ${linkKind}，避免改写无关文件`, { timeout: 10000, skip: process.platform === "win32" && linkKind.includes("symlink") }, async () => fixture(async (root) => {
      const { executeWasmPackBuild } = await api();
      const outDir = path.join(root, "safe/wasm/pkg");
      const unrelated = path.join(root, "user-notice.txt");
      const target = path.resolve(outDir, targetKind === "package" ? "LICENSE" : "../../LICENSE");
      await mkdir(outDir, { recursive: true });
      if (linkKind !== "dangling-symlink") await writeFile(unrelated, "user-owned notice");
      if (linkKind === "hardlink") await link(unrelated, target);
      else await symlink(unrelated, target);
      await assert.rejects(executeWasmPackBuild(root, command(root, outDir), async () => assert.fail("unsafe compiler target accepted")), /LICENSE/);
      if (linkKind === "dangling-symlink") await assert.rejects(readFile(unrelated), { code: "ENOENT" });
      else assert.equal(await readFile(unrelated, "utf8"), "user-owned notice");
    }));
  }
}

for (const linkKind of ["symlink", "hardlink"]) {
  test(`构建后新出现的非源 pkg LICENSE ${linkKind} 也不能被显式 copy 改写`, { timeout: 10000, skip: process.platform === "win32" && linkKind === "symlink" }, async () => fixture(async (root) => {
    const { executeWasmPackBuild } = await api();
    const outDir = path.join(root, "safe/wasm/pkg");
    const unrelated = path.join(root, "user-notice.txt");
    await writeFile(unrelated, "user-owned notice");
    await assert.rejects(executeWasmPackBuild(root, command(root, outDir), async () => {
      if (linkKind === "hardlink") await link(unrelated, path.join(outDir, "LICENSE"));
      else await symlink(unrelated, path.join(outDir, "LICENSE"));
    }), /LICENSE/);
    assert.equal(await readFile(unrelated, "utf8"), "user-owned notice");
  }));
}


test("diagnostics build invalidates stale release metadata and does not publish a capability", { timeout: 10000 }, async () => fixture(async (root) => {
  const { executeWasmPackBuild } = await api();
  const outDir = path.join(root, "safe/wasm/pkg");
  await mkdir(outDir, { recursive: true });
  for (const name of ["wasm-build-provenance.json", "verified-restore-capability.json"]) await writeFile(path.join(outDir, name), "stale release identity\n");
  const diagnostic = command(root, outDir);
  diagnostic.args.push("--features", "simulation-diagnostics");
  await executeWasmPackBuild(root, diagnostic, async () => {
    const { wasm, glue } = wasmPackageFixture();
    await writeFile(path.join(outDir, "web_wasm_bg.wasm"), wasm);
    await writeFile(path.join(outDir, "web_wasm.js"), glue);
  });
  for (const name of ["wasm-build-provenance.json", "verified-restore-capability.json"]) await assert.rejects(readFile(path.join(outDir, name)), { code: "ENOENT" });
}));


for (const featureArgs of [["--features=simulation-diagnostics"], ["-F", "simulation-diagnostics"], ["-Fsimulation-diagnostics"], ["-F=simulation-diagnostics"]]) {
  test(`显式 feature 参数 ${featureArgs.join(" ")} 清除旧 metadata 且不发布正式身份`, { timeout: 10000 }, async () => fixture(async (root) => {
    const { executeWasmPackBuild } = await api();
    const outDir = path.join(root, "safe/wasm/pkg");
    await mkdir(outDir, { recursive: true });
    for (const name of ["wasm-build-provenance.json", "verified-restore-capability.json"]) await writeFile(path.join(outDir, name), "stale release identity\n");
    const diagnostic = command(root, outDir);
    diagnostic.args.push(...featureArgs);
    const { wasm, glue } = wasmPackageFixture();
    await executeWasmPackBuild(root, diagnostic, async () => {
      await writeFile(path.join(outDir, "web_wasm_bg.wasm"), wasm);
      await writeFile(path.join(outDir, "web_wasm.js"), glue);
    });
    assert.deepEqual(await readFile(path.join(outDir, "web_wasm_bg.wasm")), wasm);
    assert.equal(await readFile(path.join(outDir, "web_wasm.js"), "utf8"), glue);
    for (const name of ["wasm-build-provenance.json", "verified-restore-capability.json"]) await assert.rejects(readFile(path.join(outDir, name)), { code: "ENOENT" });
  }));
}

test("release 命令的 source pre/post 漂移会阻止 metadata 发布", { timeout: 10000 }, async () => fixture(async (root) => {
  const { executeWasmPackBuild } = await api();
  const outDir = path.join(root, "safe/wasm/pkg");
  await assert.rejects(executeWasmPackBuild(root, command(root, outDir), async () => {
    await writeFile(path.join(root, "apps/web-wasm/src/lib.rs"), "// changed during build\n");
    const { wasm, glue } = wasmPackageFixture();
    await writeFile(path.join(outDir, "web_wasm_bg.wasm"), wasm);
    await writeFile(path.join(outDir, "web_wasm.js"), glue);
  }), /source closure changed/);
  await assert.rejects(readFile(path.join(outDir, "wasm-build-provenance.json")), { code: "ENOENT" });
}));

test("verification构建只写独立receipt，不冒充production capability", { timeout: 10000 }, async () => fixture(async root => {
  const { executeWasmPackBuild } = await api();
  const outDir = path.join(root, "safe/wasm/verification");
  const build = command(root, outDir); build.args.push("--features", "verification-harness");
  const { wasm, glue } = wasmPackageFixture();
  await executeWasmPackBuild(root, build, async () => {
    await writeFile(path.join(outDir, "web_wasm_bg.wasm"), wasm);
    await writeFile(path.join(outDir, "web_wasm.js"), glue);
  });
  const receipt = JSON.parse(await readFile(path.join(outDir, "wasm-verification-receipt.json"), "utf8"));
  assert.equal(receipt.kind, "wasm-verification-build");
  assert.equal(receipt.wasmSha256, createHash("sha256").update(wasm).digest("hex"));
  assert.deepEqual(receipt.args, build.args);
  await assert.rejects(readFile(path.join(outDir, "verified-restore-capability.json")), { code: "ENOENT" });
}));
