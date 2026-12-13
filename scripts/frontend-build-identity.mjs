import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { statSync, realpathSync } from "node:fs";
import { lstat, mkdir, readFile, readdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { promisify } from "node:util";
import { pathToFileURL } from "node:url";
import { verifySharedMemoryArtifact, verifyWebReleaseWasm } from "./check-web-release-wasm.mjs";
import { readWasmPackageMetadata, publicGlueFunctions } from "./wasm-package-capability.mjs";
import { wasmOptBin } from "./wasm-opt-bin.mjs";
import { hashSourceTree, pinnedRustcHost } from "./wasm-panic/prepare-sysroot.mjs";

const exec = promisify(execFile);
const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");
const jsonBytes = (value) => Buffer.from(`${JSON.stringify(value, null, 2)}\n`);
const excluded = new Set(["node_modules", "dist", "wasm-pkg", "wasm-pack-output", "target", ".tmp"]);
const fixedInputs = ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".cargo/config.toml", "pnpm-lock.yaml", "pnpm-workspace.yaml", "package.json"];
export const FRONTEND_RECEIPT_FILENAME = ".tmp/libos-product-build-receipt.json";
export const FRONTEND_DIST_REUSE_MISS = "FRONTEND_DIST_REUSE_MISS";
export const FRONTEND_DIST_GATE_RED = "FRONTEND_DIST_GATE_RED";

export class FrontendDistReuseError extends Error {
  constructor(code, message, options) {
    super(`${code}: ${message}`, options);
    this.name = "FrontendDistReuseError";
    this.code = code;
  }
}

export function frontendIdentitySha256(identity) { return sha256(jsonBytes(identity)); }

async function sourceRows(root, initial = fixedInputs, directories = ["apps/web", "apps/web-wasm", "packages/engine", "packages/libos", "scripts"]) {
  const paths = new Set(initial);
  const visit = async (relative) => {
    const entries = await readdir(path.join(root, relative), { withFileTypes: true });
    entries.sort((a, b) => a.name < b.name ? -1 : a.name > b.name ? 1 : 0);
    for (const entry of entries) {
      const child = path.posix.join(relative, entry.name);
      if (entry.isSymbolicLink()) throw new Error(`frontend identity 拒绝符号链接：${child}`);
      if (entry.isDirectory()) {
        if (!excluded.has(entry.name)) await visit(child);
      } else if (entry.isFile()) paths.add(child);
    }
  };
  for (const directory of directories) await visit(directory);
  const rows = [];
  for (const relative of [...paths].sort()) {
    const filename = path.join(root, relative);
    const stat = await lstat(filename);
    if (!stat.isFile() || stat.isSymbolicLink() || stat.nlink !== 1) throw new Error(`frontend identity 输入不是独立普通文件：${relative}`);
    rows.push({ path: relative, bytes: stat.size, sha256: sha256(await readFile(filename)) });
  }
  return rows;
}

function resolveExecutable(name, environment) {
  const extensions = process.platform === "win32" ? (environment.PATHEXT ?? ".EXE;.CMD;.BAT").split(";") : [""];
  for (const directory of (environment.PATH ?? "").split(path.delimiter)) {
    for (const extension of extensions) {
      const candidate = path.join(directory, `${name}${extension}`);
      try { if (statSync(candidate).isFile()) return realpathSync(candidate); } catch (error) { if (error.code !== "ENOENT") throw error; }
    }
  }
  throw new Error(`frontend identity 找不到实际可执行文件：${name}`);
}
const WASM_BINDGEN_VERSION = "wasm-bindgen 0.2.122";

async function executableIdentity(name, executable, environment, expected) {
  if (!path.isAbsolute(executable)) throw new Error(`frontend identity ${name} 路径不是绝对路径：${executable}`);
  const stat = await lstat(executable);
  if (!stat.isFile() || stat.isSymbolicLink()) throw new Error(`frontend identity ${name} 不是普通文件：${executable}`);
  let version;
  try {
    ({ stdout: version } = await exec(executable, ["--version"], { env: environment, timeout: 5000 }));
    version = version.trim();
  } catch (error) {
    throw new Error(`frontend identity 无法执行 ${name} --version：${executable}；${error.stderr?.trim() || error.message}`, { cause: error });
  }
  if (version !== expected) throw new Error(`frontend identity ${name} 版本漂移：期望 ${expected}，实际 ${version}；${executable}`);
  const bytes = await readFile(executable);
  return { name, version, executable, executableSha256: sha256(bytes) };
}

export async function resolveWasmBindgenExecutable(environment = process.env) {
  if (environment.WASM_BINDGEN !== undefined) {
    if (!path.isAbsolute(environment.WASM_BINDGEN)) throw new Error(`frontend identity WASM_BINDGEN 必须是绝对普通文件：${environment.WASM_BINDGEN}`);
    const stat = await lstat(environment.WASM_BINDGEN);
    if (!stat.isFile() || stat.isSymbolicLink()) throw new Error(`frontend identity WASM_BINDGEN 必须是绝对普通文件：${environment.WASM_BINDGEN}`);
    return executableIdentity("wasm-bindgen", environment.WASM_BINDGEN, environment, WASM_BINDGEN_VERSION);
  }
  const extensions = process.platform === "win32" ? (environment.PATHEXT ?? ".EXE;.CMD;.BAT").split(";") : [""];
  for (const directory of (environment.PATH ?? "").split(path.delimiter).filter(Boolean)) {
    for (const extension of extensions) {
      const candidate = path.resolve(directory, `wasm-bindgen${extension}`);
      try {
        const stat = await lstat(candidate);
        if (stat.isFile() && !stat.isSymbolicLink()) return executableIdentity("wasm-bindgen", candidate, environment, WASM_BINDGEN_VERSION);
      } catch (error) { if (error.code !== "ENOENT") throw error; }
    }
  }
  if (!environment.HOME) throw new Error(`frontend identity 找不到 wasm-bindgen ${WASM_BINDGEN_VERSION}，且 HOME 未设置无法扫描缓存`);
  const cache = path.join(environment.HOME, ".cache/.wasm-pack");
  let entries;
  try { entries = await readdir(cache, { withFileTypes: true }); }
  catch (error) {
    if (error.code === "ENOENT") throw new Error(`frontend identity 找不到 wasm-bindgen ${WASM_BINDGEN_VERSION}；PATH 与缓存目录均缺失：${cache}`, { cause: error });
    throw new Error(`frontend identity 无法读取 wasm-bindgen 缓存目录：${cache}；${error.message}`, { cause: error });
  }
  const candidates = entries.filter((entry) => entry.isDirectory() && entry.name.startsWith("wasm-bindgen-")).map((entry) => entry.name).sort();
  const matches = new Map();
  for (const directory of candidates) {
    const executable = path.join(cache, directory, process.platform === "win32" ? "wasm-bindgen.exe" : "wasm-bindgen");
    try {
      const stat = await lstat(executable);
      if (!stat.isFile() || stat.isSymbolicLink()) continue;
    } catch (error) {
      if (error.code === "ENOENT") continue;
      throw new Error(`frontend identity 无法检查 wasm-bindgen 缓存文件：${executable}；${error.message}`, { cause: error });
    }
    const identity = await executableIdentity("wasm-bindgen", executable, environment, WASM_BINDGEN_VERSION);
    const existing = matches.get(identity.executableSha256);
    if (existing !== undefined) continue;
    matches.set(identity.executableSha256, identity);
  }
  if (matches.size === 0) throw new Error(`frontend identity 缓存中没有 wasm-bindgen ${WASM_BINDGEN_VERSION}：${cache}`);
  if (matches.size > 1) {
    const description = [...matches.values()].map(({ executable, executableSha256 }) => `${executable} (SHA-256 ${executableSha256})`).join("；");
    throw new Error(`frontend identity wasm-bindgen 缓存歧义：同版本 ${WASM_BINDGEN_VERSION} 存在 ${matches.size} 个不同 hash；${description}`);
  }
  return matches.values().next().value;
}

async function tool(name, args, environment, expected, displayName = name) {
  const executable = resolveExecutable(name, environment);
  const { stdout } = await exec(executable, args, { env: environment, timeout: 5000 });
  const version = stdout.trim();
  if (expected !== undefined && version !== expected) throw new Error(`frontend identity ${displayName} 版本漂移：期望 ${expected}，实际 ${version}`);
  return { name: displayName, version, executable, executableSha256: sha256(await readFile(executable)) };
}

export async function captureFrontendTools(root, environment = process.env, prepareOptimizer = wasmOptBin, resolveWasmBindgen = resolveWasmBindgenExecutable, packageManager = "pnpm") {
  if (!["pnpm", "corepack"].includes(packageManager)) throw new Error("frontend identity packageManager 非法");
  const configuredPackageManager = JSON.parse(await readFile(path.join(root, "package.json"), "utf8")).packageManager;
  const rustc = (await exec("rustup", ["which", "--toolchain", "nightly-2026-09-05", "rustc"], { env: environment, timeout: 5000 })).stdout.trim();
  const rustcStat = await lstat(rustc);
  if (!path.isAbsolute(rustc) || !rustcStat.isFile()) throw new Error("frontend identity rustc 路径非法");
  const rustVersion = (await exec(rustc, ["--version"], { env: environment, timeout: 5000 })).stdout.trim();
  const optimizer = await prepareOptimizer(root);
  const optimizerExecutable = path.join(optimizer, process.platform === "win32" ? "wasm-opt.cmd" : "wasm-opt");
  const optimizerVersion = (await exec(optimizerExecutable, ["--version"], { env: environment, timeout: 5000 })).stdout.trim();
  if (!optimizerVersion.startsWith("wasm-opt version 132")) throw new Error(`frontend identity Binaryen 版本漂移：${optimizerVersion}`);
  return {
    node: { name: "node", version: process.version, executable: process.execPath, executableSha256: sha256(await readFile(process.execPath)) },
    pnpm: packageManager === "corepack"
      ? await tool("corepack", ["pnpm", "--version"], environment, configuredPackageManager?.split("@")[1], "corepack pnpm")
      : await tool("pnpm", ["--version"], environment, configuredPackageManager?.split("@")[1]),
    wasmPack: await tool("wasm-pack", ["--version"], environment, "wasm-pack 0.13.1"),
    wasmBindgen: await resolveWasmBindgen(environment),
    rustc: { name: "rustc", version: rustVersion, executable: rustc, executableSha256: sha256(await readFile(rustc)) },
    binaryen: { name: "wasm-opt", version: optimizerVersion, executable: optimizerExecutable, executableSha256: sha256(await readFile(optimizerExecutable)) },
  };
}

export async function captureFrontendTargetLibraries(tools, environment = process.env, execute = exec) {
  const rustc = tools.rustc.executable;
  const version = (await execute(rustc, ["-vV"], { env: environment, timeout: 5000 })).stdout;
  const host = pinnedRustcHost(version);
  const sysroot = (await execute(rustc, ["--print", "sysroot"], { env: environment, timeout: 5000 })).stdout.trim();
  if (!path.isAbsolute(sysroot) || /[\r\n]/.test(sysroot)) throw new Error(`frontend identity rustc sysroot 路径非法：${sysroot}`);
  const targets = [];
  for (const triple of [...new Set([host, "wasm32-unknown-unknown"])]) {
    const directory = path.join(sysroot, "lib/rustlib", triple);
    targets.push({ triple, path: directory, treeSha256: await hashSourceTree(directory) });
  }
  return { sysroot, host, targets };
}

export async function captureFrontendBuildIdentity({ root, jobs, packageManager = "pnpm", pagesBase, environment = process.env, captureTools = captureFrontendTools,
  captureTargetLibraries = (tools, env) => captureFrontendTargetLibraries(tools, env),
  captureSysrootPatches = () => sourceRows(path.resolve(import.meta.dirname, "../packages/libos/tools"), [], ["."]),
  resolveWasmFlags = async () => JSON.parse((await exec("cargo", ["+nightly-2026-09-05", "-Zunstable-options", "config", "get", "--format=json", "target.wasm32-unknown-unknown.rustflags"],
    { cwd: path.join(root, "apps/web-wasm"), env: environment, timeout: 5000 })).stdout).target["wasm32-unknown-unknown"].rustflags } = {}) {
  if (!path.isAbsolute(root)) throw new Error("frontend identity root 必须为绝对路径");
  if (!Number.isSafeInteger(jobs) || jobs < 1) throw new Error("frontend identity jobs 必须为正整数");
  if (!["pnpm", "corepack"].includes(packageManager)) throw new Error("frontend identity packageManager 非法");
  const rustcWrapper = environment.RUSTC_WRAPPER;
  const wrapper = { sourceSha256: sha256(await readFile(path.join(import.meta.dirname, "wasm-panic/rustc-wrapper.rs"))),
    ambientContentSha256: rustcWrapper === undefined ? null : sha256(await readFile(rustcWrapper)) };
  const configuredFlags = await resolveWasmFlags();
  const panic = environment.LIBOS_WASM_PANIC ?? "unwind";
  if (!["abort", "unwind"].includes(panic) || configuredFlags.filter((flag) => flag.startsWith("panic=")).join() !== "panic=unwind") throw new Error("frontend identity product panic flags 非法");
  const tools = await captureTools(root, environment, undefined, undefined, packageManager);
  const identity = {
    schema: 1,
    rows: await sourceRows(root),
    tools,
    targetLibraries: await captureTargetLibraries(tools, environment),
    buildArgs: { jobs, packageManager, pagesBase: pagesBase ?? null },
    environment: {
      RUSTUP_TOOLCHAIN: "nightly-2026-09-05",
      CARGO_BUILD_JOBS: String(jobs),
      CARGO_ENCODED_RUSTFLAGS: configuredFlags.map((flag) => flag === "panic=unwind" ? `panic=${panic}` : flag).join("\x1f"),
      RUSTC_WRAPPER: wrapper,
      LIBOS_WASM_PANIC: panic,
      WASM_PACK_NO_OPT: environment.WASM_PACK_NO_OPT ?? null,
    },
    sysrootPatches: await captureSysrootPatches(),
  };
  return identity;
}

export async function captureDistFiles(distDirectory) {
  const files = [];
  const visit = async (relative = "") => {
    const entries = await readdir(path.join(distDirectory, relative), { withFileTypes: true });
    entries.sort((a, b) => a.name < b.name ? -1 : a.name > b.name ? 1 : 0);
    for (const entry of entries) {
      const child = path.posix.join(relative, entry.name);
      const stat = await lstat(path.join(distDirectory, child));
      if (stat.isSymbolicLink()) throw new Error(`dist 拒绝 symbolic link：${child}`);
      if (stat.isDirectory()) { await visit(child); continue; }
      if (!stat.isFile() || stat.nlink !== 1) throw new Error(`dist 拒绝 hardlink 或非普通文件：${child}`);
      const bytes = await readFile(path.join(distDirectory, child));
      files.push({ path: child, bytes: bytes.length, sha256: sha256(bytes) });
    }
  };
  await visit();
  return files;
}

export async function captureFrontendPackageIdentity(root) {
  const directory = path.join(root, "apps/web/wasm-pkg");
  const directoryStat = await lstat(directory);
  if (!directoryStat.isDirectory() || directoryStat.isSymbolicLink()) throw new Error("frontend package 目录必须是普通目录");
  for (const name of ["web_wasm_bg.wasm", "web_wasm.js", "wasm-build-provenance.json", "verified-restore-capability.json"]) {
    const stat = await lstat(path.join(directory, name));
    if (!stat.isFile() || stat.isSymbolicLink() || stat.nlink !== 1) throw new Error(`frontend package 文件必须是独立普通文件：${name}`);
  }
  const metadata = await readWasmPackageMetadata(directory);
  const wasm = await readFile(path.join(directory, "web_wasm_bg.wasm"));
  const glue = await readFile(path.join(directory, "web_wasm.js"));
  const typescript = (await import(pathToFileURL(path.join(root, "apps/web/node_modules/typescript/lib/typescript.js")))).default;
  const glueExports = new Set(publicGlueFunctions(typescript, glue.toString("utf8")));
  const exports = WebAssembly.Module.exports(new WebAssembly.Module(wasm)).filter(({ kind, name }) => kind === "function" && glueExports.has(name)).map(({ name }) => name).sort();
  if (JSON.stringify(exports) !== JSON.stringify(metadata.capability.exports)) throw new Error("frontend package 实际 WASM/glue exports 与 capability 不一致");
  if (sha256(wasm) !== metadata.provenance.wasmSha256 || sha256(glue) !== metadata.provenance.glueSha256) throw new Error("frontend package 实际 WASM/glue hash 与 provenance 不一致");
  return {
    provenance: metadata.provenance, capability: metadata.capability,
    provenanceSha256: sha256(metadata.provenanceBytes), capabilitySha256: sha256(metadata.capabilityBytes),
    wasmSha256: sha256(wasm), glueSha256: sha256(glue), exports,
  };
}

export async function writeFrontendBuildReceipt({ root, distDirectory, identity, startedAt, finishedAt }) {
  const packageIdentity = await captureFrontendPackageIdentity(root);
  const distFiles = await captureDistFiles(distDirectory);
  const receipt = { schema: 1, kind: "frontend-product-build", identity, identitySha256: frontendIdentitySha256(identity),
    package: packageIdentity, distFiles, distSha256: sha256(jsonBytes(distFiles)), startedAt, finishedAt };
  const filename = path.join(root, FRONTEND_RECEIPT_FILENAME);
  await mkdir(path.dirname(filename), { recursive: true });
  await writeFile(filename, jsonBytes(receipt), { flag: "wx" });
  return receipt;
}

const hex = /^[a-f0-9]{64}$/;
const exactKeys = (value, keys) => value !== null && typeof value === "object" && !Array.isArray(value) && Object.keys(value).length === keys.length && keys.every((key) => Object.hasOwn(value, key));

const isHash = (value) => typeof value === "string" && hex.test(value);
const isFileRow = (row) => exactKeys(row, ["path", "bytes", "sha256"]) && typeof row.path === "string" && row.path.length > 0
  && !path.posix.isAbsolute(row.path) && !row.path.split("/").some((part) => !part || part === "." || part === "..")
  && Number.isSafeInteger(row.bytes) && row.bytes >= 0 && isHash(row.sha256);
const isToolIdentity = (toolIdentity) => exactKeys(toolIdentity, ["name", "version", "executable", "executableSha256"])
  && typeof toolIdentity.name === "string" && toolIdentity.name.length > 0 && typeof toolIdentity.version === "string" && toolIdentity.version.length > 0
  && typeof toolIdentity.executable === "string" && path.isAbsolute(toolIdentity.executable) && isHash(toolIdentity.executableSha256);
const isExports = (exports) => Array.isArray(exports) && exports.every((name) => typeof name === "string" && name.length > 0)
  && new Set(exports).size === exports.length && exports.every((name, index) => index === 0 || exports[index - 1] < name);

function validateReceipt(receipt) {
  if (!exactKeys(receipt, ["schema", "kind", "identity", "identitySha256", "package", "distFiles", "distSha256", "startedAt", "finishedAt"])
      || receipt.schema !== 1 || receipt.kind !== "frontend-product-build" || !exactKeys(receipt.identity, ["schema", "rows", "tools", "targetLibraries", "buildArgs", "environment", "sysrootPatches"])
      || receipt.identity.schema !== 1 || !Array.isArray(receipt.identity.rows) || !Array.isArray(receipt.distFiles)
      || !exactKeys(receipt.identity.tools, ["node", "pnpm", "wasmPack", "wasmBindgen", "rustc", "binaryen"])
      || !Object.values(receipt.identity.tools).every(isToolIdentity)
      || !exactKeys(receipt.identity.buildArgs, ["jobs", "packageManager", "pagesBase"])
      || !Number.isSafeInteger(receipt.identity.buildArgs.jobs) || receipt.identity.buildArgs.jobs < 1
      || !["pnpm", "corepack"].includes(receipt.identity.buildArgs.packageManager)
      || !(receipt.identity.buildArgs.pagesBase === null || typeof receipt.identity.buildArgs.pagesBase === "string")
      || !exactKeys(receipt.identity.environment, ["RUSTUP_TOOLCHAIN", "CARGO_BUILD_JOBS", "CARGO_ENCODED_RUSTFLAGS", "RUSTC_WRAPPER", "LIBOS_WASM_PANIC", "WASM_PACK_NO_OPT"])
      || !["RUSTUP_TOOLCHAIN", "CARGO_BUILD_JOBS", "CARGO_ENCODED_RUSTFLAGS", "LIBOS_WASM_PANIC"].every((key) => typeof receipt.identity.environment[key] === "string")
      || !(receipt.identity.environment.WASM_PACK_NO_OPT === null || typeof receipt.identity.environment.WASM_PACK_NO_OPT === "string")
      || !exactKeys(receipt.identity.environment.RUSTC_WRAPPER, ["sourceSha256", "ambientContentSha256"])
      || !isHash(receipt.identity.environment.RUSTC_WRAPPER.sourceSha256)
      || !(receipt.identity.environment.RUSTC_WRAPPER.ambientContentSha256 === null || isHash(receipt.identity.environment.RUSTC_WRAPPER.ambientContentSha256))
      || !Array.isArray(receipt.identity.sysrootPatches)
      || !exactKeys(receipt.identity.targetLibraries, ["sysroot", "host", "targets"])
      || !path.isAbsolute(receipt.identity.targetLibraries.sysroot)
      || typeof receipt.identity.targetLibraries.host !== "string" || !receipt.identity.targetLibraries.host
      || !Array.isArray(receipt.identity.targetLibraries.targets) || receipt.identity.targetLibraries.targets.length !== 2
      || !receipt.identity.targetLibraries.targets.every((target) => exactKeys(target, ["triple", "path", "treeSha256"])
        && typeof target.triple === "string" && target.triple.length > 0 && path.isAbsolute(target.path) && isHash(target.treeSha256))
      || !receipt.identity.targetLibraries.targets.some(({ triple }) => triple === receipt.identity.targetLibraries.host)
      || !receipt.identity.targetLibraries.targets.some(({ triple }) => triple === "wasm32-unknown-unknown")
      || !exactKeys(receipt.package, ["provenance", "capability", "provenanceSha256", "capabilitySha256", "wasmSha256", "glueSha256", "exports"])
      || !exactKeys(receipt.package.provenance, ["kind", "sourceSha256", "wasmSha256", "glueSha256", "profile", "toolchain", "buildConfig"])
      || receipt.package.provenance.kind !== "wasm-build-provenance" || receipt.package.provenance.profile !== "release"
      || !["sourceSha256", "wasmSha256", "glueSha256"].every((key) => isHash(receipt.package.provenance[key]))
      || typeof receipt.package.provenance.toolchain !== "string" || !receipt.package.provenance.toolchain
      || !exactKeys(receipt.package.provenance.buildConfig, ["panic", "wasmPackNoOpt"])
      || !["abort", "unwind"].includes(receipt.package.provenance.buildConfig.panic)
      || !(receipt.package.provenance.buildConfig.wasmPackNoOpt === null || typeof receipt.package.provenance.buildConfig.wasmPackNoOpt === "string")
      || !exactKeys(receipt.package.capability, ["kind", "wasmSha256", "glueSha256", "sourceSha256", "buildManifestSha256", "exports"])
      || receipt.package.capability.kind !== "verified-package"
      || !["wasmSha256", "glueSha256", "sourceSha256", "buildManifestSha256"].every((key) => isHash(receipt.package.capability[key]))
      || !isExports(receipt.package.capability.exports) || !isExports(receipt.package.exports)
      || !["provenanceSha256", "capabilitySha256", "wasmSha256", "glueSha256"].every((key) => isHash(receipt.package[key]))
      || !isHash(receipt.identitySha256) || !isHash(receipt.distSha256)
      || typeof receipt.startedAt !== "string" || typeof receipt.finishedAt !== "string" || Number.isNaN(Date.parse(receipt.startedAt)) || Number.isNaN(Date.parse(receipt.finishedAt))) throw new Error("frontend 收据 schema 非法");
  for (const row of [...receipt.identity.rows, ...receipt.identity.sysrootPatches, ...receipt.distFiles]) {
    if (!isFileRow(row)) throw new Error("frontend 收据文件行非法");
  }
  const paths = receipt.distFiles.map(({ path: p }) => p);
  if (new Set(paths).size !== paths.length) throw new Error("frontend 收据 dist 白名单重复");
  if (frontendIdentitySha256(receipt.identity) !== receipt.identitySha256 || sha256(jsonBytes(receipt.distFiles)) !== receipt.distSha256) throw new Error("frontend 收据 hash 自校验失败");
}

async function captureDistPackageIdentity(distDirectory, packageIdentity, files) {
  const gateError = (message) => new FrontendDistReuseError(FRONTEND_DIST_GATE_RED, message);
  const wasmFiles = files.filter(({ path: relative }) => relative.endsWith(".wasm"));
  if (wasmFiles.length !== 1) throw gateError(`dist 必须包含唯一 game WASM，实际 ${wasmFiles.length} 个`);
  const wasmPath = wasmFiles[0].path;
  const wasm = await readFile(path.join(distDirectory, wasmPath));
  if (sha256(wasm) !== packageIdentity.wasmSha256) throw gateError("dist 实际 WASM hash 与 receipt.package 不一致");
  const wasmExports = WebAssembly.Module.exports(new WebAssembly.Module(wasm)).filter(({ kind, name }) => kind === "function").map(({ name }) => name).sort();
  const wasmFunctionExports = new Set(wasmExports);
  if (packageIdentity.exports.some((name) => !wasmFunctionExports.has(name))) throw gateError("receipt.package 公开 exports 不是 dist 实际 WASM 函数导出的子集");
  const escapeRegExp = (value) => value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const escapedWasmPath = escapeRegExp(wasmPath);
  const wasmReference = new RegExp(`(?:^|[\\s\"'\\x60(=])/?${escapedWasmPath}(?=$|[\\s\"'\\x60),?])`);
  const exportReferences = packageIdentity.exports.map((name) => new RegExp(`(?:^|[^A-Za-z0-9_$])${escapeRegExp(name)}(?=$|[^A-Za-z0-9_$])`));
  const memoryConstructor = /new\s+WebAssembly\s*\.\s*Memory\s*\(\s*\{([^{}]*)\}\s*\)/g;
  const hasSharedTrue = /\bshared\s*:\s*(?:true|!\s*0)\b/;
  const hasMaximum = /\bmaximum\s*:\s*32768\b/;
  const bundles = [];
  for (const file of files.filter(({ path: relative }) => relative.endsWith(".js"))) {
    const source = await readFile(path.join(distDirectory, file.path), "utf8");
    const hasSharedMemory = [...source.matchAll(memoryConstructor)].some(([, body]) => hasSharedTrue.test(body) && hasMaximum.test(body));
    if (wasmReference.test(source) && hasSharedMemory && exportReferences.every((reference) => reference.test(source))) bundles.push(file.path);
  }
  if (bundles.length === 0) throw gateError("dist JS 缺少同时引用精确 WASM、包含全部 exports 与 shared WebAssembly.Memory 引导的 bundle");
  return { wasmPath, bundlePaths: bundles, wasmSha256: sha256(wasm), glueSha256: packageIdentity.glueSha256, exports: packageIdentity.exports };
}

async function verifyReusableFrontendDistInternal({ root, distDirectory, jobs, packageManager = "pnpm", pagesBase, environment = process.env,
  captureIdentity = captureFrontendBuildIdentity, readPackage = captureFrontendPackageIdentity,
  verifyRelease = verifyWebReleaseWasm, verifyShared = verifySharedMemoryArtifact } = {}) {
  const expectedDist = path.join(root, "apps/web/dist");
  if (distDirectory !== expectedDist) throw new Error(`frontend dist 复用仅接受固定 apps/web/dist：${expectedDist}`);
  for (const directory of [path.join(root, "apps/web"), expectedDist]) {
    const stat = await lstat(directory);
    if (!stat.isDirectory() || stat.isSymbolicLink()) throw new Error(`frontend dist 拒绝 symbolic link 或非目录：${directory}`);
  }
  for (const name of ["STOCK_GAME_WASM_PKG", "WASM_PKG"]) if (environment[name] !== undefined) throw new Error(`frontend dist 复用拒绝环境重定向 ${name}`);
  const receiptPath = path.join(root, FRONTEND_RECEIPT_FILENAME);
  const receiptStat = await lstat(receiptPath);
  if (!receiptStat.isFile() || receiptStat.isSymbolicLink() || receiptStat.nlink !== 1) throw new Error("frontend 收据必须是独立普通文件");
  const receipt = JSON.parse(await readFile(receiptPath, "utf8"));
  validateReceipt(receipt);
  const expectedJobs = jobs ?? receipt.identity.buildArgs.jobs;
  const current = await captureIdentity({ root, jobs: expectedJobs, packageManager: packageManager ?? receipt.identity.buildArgs.packageManager,
    pagesBase: pagesBase ?? receipt.identity.buildArgs.pagesBase, environment });
  if (JSON.stringify(current) !== JSON.stringify(receipt.identity)) throw new Error("frontend identity 漂移：源码、工具链或构建参数与收据不一致");
  const packageIdentity = await readPackage(root);
  if (JSON.stringify(packageIdentity) !== JSON.stringify(receipt.package)) throw new Error("frontend package provenance/capability 或实际 WASM/glue/exports 漂移");
  const files = await captureDistFiles(distDirectory);
  if (JSON.stringify(files) !== JSON.stringify(receipt.distFiles)) {
    const protectedPaths = new Set(receipt.distFiles.filter(({ path: relative }) => relative.endsWith(".wasm")
      || relative.endsWith(".js")).map(({ path: p }) => p));
    const drifted = files.find(({ path: p }) => protectedPaths.has(p) && JSON.stringify(files.find((row) => row.path === p)) !== JSON.stringify(receipt.distFiles.find((row) => row.path === p)));
    if (drifted !== undefined) throw new FrontendDistReuseError(FRONTEND_DIST_GATE_RED, `dist 受保护产物漂移：${drifted.path}`);
    throw new FrontendDistReuseError(FRONTEND_DIST_REUSE_MISS, "frontend dist 文件白名单或 hash 漂移");
  }
  try { await captureDistPackageIdentity(distDirectory, packageIdentity, files); }
  catch (error) {
    if (error instanceof FrontendDistReuseError) throw error;
    throw new FrontendDistReuseError(FRONTEND_DIST_GATE_RED, `dist 实际产物绑定失败：${error instanceof Error ? error.message : String(error)}`, { cause: error });
  }
  for (const [name, gate, argument] of [["release", verifyRelease, distDirectory], ["shared memory", verifyShared, packageDirectory(root)]]) {
    try { await gate(argument); }
    catch (error) { throw new FrontendDistReuseError(FRONTEND_DIST_GATE_RED, `${name} gate 实际产物门禁失败：${error instanceof Error ? error.message : String(error)}`, { cause: error }); }
  }
  return { source: path.relative(root, receiptPath), ...receipt.package, distSha256: receipt.distSha256 };
}

export async function verifyReusableFrontendDist(options) {
  try { return await verifyReusableFrontendDistInternal(options); }
  catch (error) {
    if (error instanceof FrontendDistReuseError) throw error;
    throw new FrontendDistReuseError(FRONTEND_DIST_REUSE_MISS, error instanceof Error ? error.message : String(error), { cause: error });
  }
}

function packageDirectory(root) { return path.join(root, "apps/web/wasm-pkg"); }
