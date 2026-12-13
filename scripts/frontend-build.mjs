import { cp, lstat, mkdir, mkdtemp, readFile, rename, rm, writeFile } from "node:fs/promises";
import { createHash } from "node:crypto";
import { availableParallelism, tmpdir } from "node:os";
import path from "node:path";
import { performance } from "node:perf_hooks";
import { fileURLToPath } from "node:url";
import { executeBuildCommand, parseBuildArgs } from "./build-targets.mjs";
import { createFrontendCommands } from "./frontend-build-plan.mjs";
import { runBoundedCommand } from "./run-with-deadline.mjs";
import { executeWasmPackBuild } from "./wasm-pack-build.mjs";
import { captureWasmBuildSourceIdentity, invalidateWasmPackageMetadata, produceWasmPackageMetadata, verifyReusableWasmPackage } from "./wasm-package-capability.mjs";
import { wasmOptBin } from "./wasm-opt-bin.mjs";
import { withFrontendWasmSysroot } from "./frontend-wasm-sysroot.mjs";
import { captureFrontendBuildIdentity, FRONTEND_RECEIPT_FILENAME, writeFrontendBuildReceipt } from "./frontend-build-identity.mjs";

const rootDirectory = path.resolve(import.meta.dirname, "..");
export const FRONTEND_COMPILE_RECEIPT = ".tmp/frontend-build-compile.json";
const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");
const jsonBytes = (value) => Buffer.from(`${JSON.stringify(value, null, 2)}\n`);

export function parseFrontendArgs(arguments_, cpuCount = availableParallelism()) {
  const remaining = [...arguments_];
  const pagesIndex = remaining.indexOf("--pages-base");
  let pagesBase;
  if (pagesIndex !== -1) {
    pagesBase = remaining[pagesIndex + 1];
    if (typeof pagesBase !== "string" || pagesBase !== pagesBase.trim() || pagesBase.split("/").some((part) => part === "." || part === "..") || !/^\/(?:[A-Za-z0-9_.-]+\/)*$/.test(pagesBase)) throw new Error("--pages-base requires / or a repository path such as /stock_market_game/.");
    remaining.splice(pagesIndex, 2);
    if (remaining.includes("--pages-base")) throw new Error("duplicate option: --pages-base");
  }
  const managerIndex = remaining.indexOf("--package-manager");
  let packageManager = "pnpm";
  if (managerIndex !== -1) {
    packageManager = remaining[managerIndex + 1];
    if (!["pnpm", "corepack"].includes(packageManager)) throw new Error("--package-manager requires pnpm or corepack.");
    remaining.splice(managerIndex, 2);
    if (remaining.includes("--package-manager")) throw new Error("duplicate option: --package-manager");
  }
  let phase = "all";
  let phaseSeen = false;
  for (let index = 0; index < remaining.length; index++) {
    const argument = remaining[index];
    if (argument !== "--phase" && !argument.startsWith("--phase=")) continue;
    if (phaseSeen) throw new Error("duplicate option: --phase");
    phaseSeen = true;
    phase = argument === "--phase" ? remaining[++index] : argument.slice("--phase=".length);
    if (!["compile", "package", "all"].includes(phase)) throw new Error("--phase requires compile, package or all.");
    remaining.splice(argument === "--phase" ? index - 1 : index, 2);
    index--;
  }
  const options = parseBuildArgs(["webui", ...remaining], cpuCount);
  if (options.output !== undefined || options.frontendDist !== undefined) throw new Error("frontend build accepts only --jobs N, --dry-run, --phase compile|package|all, --package-manager pnpm|corepack or --help.");
  return { ...options, packageManager, pagesBase, phase };
}

export function createFrontendPlan(options, { root = rootDirectory, host = process.platform === "win32" ? "windows" : process.platform === "darwin" ? "macos" : process.platform } = {}) {
  const frontend = path.join(root, "apps/web");
  const wasmPackage = path.join(root, "apps/web-wasm/wasm-pack-output/frontend/wasm/pkg");
  const env = { CARGO_TARGET_DIR: path.join(root, "target") };
  return { root, frontend, frontendDist: path.join(frontend, "dist"), wasmPackage, deadlineMs: 300000,
    packageManager: options.packageManager ?? "pnpm", pagesBase: options.pagesBase, phase: options.phase ?? "all",
    commands: createFrontendCommands({ root, host, jobs: options.jobs, frontend, wasmPackage, env, pagesBase: options.pagesBase, packageManager: options.packageManager === undefined ? "pnpm" : options.packageManager }) };
}

async function ensureDirectory(root, directory) {
  const relative = path.relative(root, directory);
  if (!relative || relative.startsWith("..") || path.isAbsolute(relative)) throw new Error(`unsafe frontend directory: ${directory}`);
  let current = root;
  for (const component of relative.split(path.sep)) {
    current = path.join(current, component);
    let stat;
    try { stat = await lstat(current); } catch (error) {
      if (error.code !== "ENOENT") throw error;
      await mkdir(current);
      stat = await lstat(current);
    }
    if (stat.isSymbolicLink() || !stat.isDirectory()) throw new Error(`frontend directory is a symbolic link or non-directory: ${current}`);
  }
}

async function executeAll(plan, { commandRunner = executeBuildCommand, withSysroot = withFrontendWasmSysroot, captureIdentity = captureFrontendBuildIdentity, writeReceipt = writeFrontendBuildReceipt, verifyWasmPackage = verifyReusableWasmPackage }) {
  const startedAt = new Date().toISOString();
  const identity = await captureIdentity({ root: plan.root, jobs: Number(plan.commands.find(({ command }) => command === "wasm-pack")?.env.CARGO_BUILD_JOBS),
    packageManager: plan.packageManager ?? "pnpm", pagesBase: plan.pagesBase, environment: process.env });
  const receiptPath = path.join(plan.root, FRONTEND_RECEIPT_FILENAME);
  await rm(receiptPath, { force: true });
  await ensureDirectory(plan.root, path.dirname(plan.wasmPackage));
  await ensureDirectory(plan.root, path.join(plan.root, "target"));
  for (let index = 0; index < plan.commands.length; index++) {
    const command = plan.commands[index];
    if (command.command === "wasm-pack") {
      const verification = await verifyWasmPackage({ root: plan.root, outDir: plan.wasmPackage, command, environment: process.env });
      if (verification === null || typeof verification !== "object" || typeof verification.reused !== "boolean"
          || (!verification.reused && (typeof verification.reason !== "string" || verification.reason.length === 0))) {
        throw new Error("WASM package reuse verifier returned an invalid result");
      }
      if (verification.reused) {
        process.stdout.write("[frontend build] wasm package reuse\n");
        continue;
      }
      process.stdout.write(`[frontend build] wasm package reuse miss: ${verification.reason}\n`);
    }
    process.stdout.write(`[frontend build] ${command.command} ${command.args.join(" ")}\n`);
    if (command.command === "wasm-pack") {
      await ensureDirectory(plan.root, plan.wasmPackage);
      await rm(plan.wasmPackage, { recursive: true });
      await mkdir(plan.wasmPackage);
    }
    if (command.action === "copy-wasm") {
      const destination = path.join(plan.frontend, "wasm-pkg");
      await ensureDirectory(plan.root, plan.wasmPackage);
      await ensureDirectory(plan.root, destination);
      await rm(destination, { recursive: true });
      await cp(plan.wasmPackage, destination, { recursive: true, errorOnExist: true, force: false });
      const parallelCommands = plan.commands.slice(index + 1, index + 3);
      const results = await Promise.allSettled(parallelCommands.map((parallelCommand) => {
        process.stdout.write(`[frontend build] ${parallelCommand.command} ${parallelCommand.args.join(" ")}\n`);
        return commandRunner(parallelCommand);
      }));
      const errors = results.flatMap((result, parallelIndex) => result.status === "rejected"
        ? [`${parallelCommands[parallelIndex].command}: ${result.reason?.message ?? String(result.reason)}`] : []);
      if (errors.length > 0) throw new AggregateError(errors, `parallel frontend build failed: ${errors.join("; ")}`);
      index += parallelCommands.length;
    } else if (command.command === "wasm-pack") await withSysroot(command, (configured) => executeWasmPackBuild(plan.root, configured, commandRunner), { tempRoot: process.env.STOCK_FRONTEND_SYSROOT_TEMP_ROOT || tmpdir() });
    else await commandRunner(command);
  }
  const current = await captureIdentity({ root: plan.root, jobs: Number(plan.commands.find(({ command }) => command === "wasm-pack")?.env.CARGO_BUILD_JOBS),
    packageManager: plan.packageManager ?? "pnpm", pagesBase: plan.pagesBase, environment: process.env });
  if (JSON.stringify(current) !== JSON.stringify(identity)) throw new Error("frontend identity 在构建期间漂移；未发布 dist 收据");
  await writeReceipt({ root: plan.root, distDirectory: plan.frontendDist, identity, startedAt, finishedAt: new Date().toISOString() });
}

const exactKeys = (value, keys) => value !== null && typeof value === "object" && !Array.isArray(value)
  && Object.keys(value).length === keys.length && keys.every((key) => Object.hasOwn(value, key));

function compileReceiptPath(plan) { return path.join(plan.root, FRONTEND_COMPILE_RECEIPT); }

async function readCompileReceipt(plan, identity, jobs) {
  const filename = compileReceiptPath(plan);
  let receipt;
  try { receipt = JSON.parse(await readFile(filename, "utf8")); }
  catch (error) { throw new Error(`frontend compile receipt 无法读取或解析：${filename}；${error.message}`, { cause: error }); }
  if (!exactKeys(receipt, ["identity", "rawWasmSha256", "rawGlueSha256", "packageDirectory", "jobs", "packageManager", "pagesBase", "buildConfig"])
      || !exactKeys(receipt.identity, ["schema", "rows", "tools", "targetLibraries", "buildArgs", "environment", "sysrootPatches"])
      || receipt.identity.schema !== 1 || receipt.jobs !== jobs || receipt.packageManager !== plan.packageManager
      || receipt.pagesBase !== (plan.pagesBase ?? null) || !exactKeys(receipt.identity.buildArgs, ["jobs", "packageManager", "pagesBase"])
      || receipt.identity.buildArgs.jobs !== jobs || receipt.identity.buildArgs.packageManager !== receipt.packageManager
      || receipt.identity.buildArgs.pagesBase !== receipt.pagesBase || !exactKeys(receipt.buildConfig, ["RUSTUP_TOOLCHAIN", "CARGO_BUILD_JOBS", "CARGO_ENCODED_RUSTFLAGS", "RUSTC_WRAPPER", "LIBOS_WASM_PANIC", "WASM_PACK_NO_OPT"])
      || !["rawWasmSha256", "rawGlueSha256"].every((key) => typeof receipt[key] === "string" && /^[a-f0-9]{64}$/.test(receipt[key]))
      || receipt.packageDirectory !== plan.wasmPackage) throw new Error(`frontend compile receipt schema 或构建参数不匹配：${filename}`);
  if (JSON.stringify(receipt.identity) !== JSON.stringify(identity)) throw new Error("frontend compile receipt identity 漂移：源码、工具链或环境与当前 package 不一致");
  if (JSON.stringify(receipt.buildConfig) !== JSON.stringify(identity.environment)) throw new Error("frontend compile receipt buildConfig 漂移");
  for (const name of ["web_wasm_bg.wasm", "web_wasm.js"]) {
    const artifact = path.join(plan.wasmPackage, name);
    const stat = await lstat(artifact);
    if (!stat.isFile() || stat.isSymbolicLink() || stat.nlink !== 1) throw new Error(`frontend compile receipt raw artifact 不是独立普通文件：${artifact}`);
    const bytes = await readFile(artifact);
    const key = name.endsWith(".wasm") ? "rawWasmSha256" : "rawGlueSha256";
    if (bytes.length === 0 || sha256(bytes) !== receipt[key]) throw new Error(`frontend compile receipt ${key} 与 raw artifact 不一致：${artifact}`);
  }
  return receipt;
}

async function optimizeWasm({ root, input, output, binaryen, commandRunner }) {
  const bin = await wasmOptBin(root);
  const executable = path.join(bin, process.platform === "win32" ? "wasm-opt.cmd" : "wasm-opt");
  await commandRunner({ command: executable, args: ["-O3", "--enable-reference-types", "--enable-multivalue", "--enable-bulk-memory", "--enable-threads", "-o", output, input], cwd: root, env: { ...process.env } });
}

async function executeFrontendPhase(plan, phase, { commandRunner = executeBuildCommand, withSysroot = withFrontendWasmSysroot,
  captureIdentity = captureFrontendBuildIdentity, writeReceipt = writeFrontendBuildReceipt, optimize = optimizeWasm }) {
  const startedAt = new Date().toISOString();
  const jobs = Number(plan.commands.find(({ command }) => command === "wasm-pack")?.env.CARGO_BUILD_JOBS);
  const identityEnvironment = phase === "compile" ? { ...process.env, WASM_PACK_NO_OPT: "1" } : process.env;
  const identity = await captureIdentity({ root: plan.root, jobs, packageManager: plan.packageManager ?? "pnpm", pagesBase: plan.pagesBase, environment: identityEnvironment });
  if (!["compile", "package"].includes(plan.phase)) throw new Error(`frontend phase 非法：${plan.phase}`);
  await rm(path.join(plan.root, FRONTEND_RECEIPT_FILENAME), { force: true });
  await ensureDirectory(plan.root, path.dirname(plan.wasmPackage));
  const wasmCommand = plan.commands.find(({ command }) => command === "wasm-pack");
  let commands;
  if (phase === "compile") {
    await rm(compileReceiptPath(plan), { force: true });
    const compileCommand = { ...wasmCommand, args: [...wasmCommand.args], env: { ...wasmCommand.env, WASM_PACK_NO_OPT: "1" } };
    const featuresIndex = compileCommand.args.findIndex((arg) => arg === "--features" || arg.startsWith("--features="));
    compileCommand.args.splice(featuresIndex === -1 ? compileCommand.args.length : featuresIndex, 0, "--no-opt");
    commands = [plan.commands[0], compileCommand];
    for (const command of commands) {
      process.stdout.write(`[frontend build] ${command.command} ${command.args.join(" ")}\n`);
      if (command.command === "wasm-pack") {
        await ensureDirectory(plan.root, plan.wasmPackage);
        await rm(plan.wasmPackage, { recursive: true });
        await mkdir(plan.wasmPackage);
        await withSysroot(command, (configured) => executeWasmPackBuild(plan.root, configured, commandRunner), { tempRoot: process.env.STOCK_FRONTEND_SYSROOT_TEMP_ROOT || tmpdir() });
      } else await commandRunner(command);
    }
    const current = await captureIdentity({ root: plan.root, jobs, packageManager: plan.packageManager ?? "pnpm", pagesBase: plan.pagesBase, environment: identityEnvironment });
    if (JSON.stringify(current) !== JSON.stringify(identity)) throw new Error("frontend identity 在 compile 构建期间漂移；未发布 compile 收据");
    const [rawWasm, rawGlue] = await Promise.all([readFile(path.join(plan.wasmPackage, "web_wasm_bg.wasm")), readFile(path.join(plan.wasmPackage, "web_wasm.js"))]);
    if (rawWasm.length === 0 || rawGlue.length === 0) throw new Error("compile raw WASM/glue 不得为空");
    const receipt = { identity, rawWasmSha256: sha256(rawWasm), rawGlueSha256: sha256(rawGlue), packageDirectory: plan.wasmPackage,
      jobs, packageManager: plan.packageManager ?? "pnpm", pagesBase: plan.pagesBase ?? null, buildConfig: identity.environment };
    const filename = compileReceiptPath(plan);
    await mkdir(path.dirname(filename), { recursive: true });
    await rm(filename, { force: true });
    await writeFile(filename, jsonBytes(receipt), { flag: "wx" });
    return receipt;
  }
  const compileIdentity = { ...identity, environment: { ...identity.environment, WASM_PACK_NO_OPT: "1" } };
  await readCompileReceipt(plan, compileIdentity, jobs);
  const sourceSnapshot = await captureWasmBuildSourceIdentity(plan.root);
  const input = path.join(plan.wasmPackage, "web_wasm_bg.wasm");
  const temporary = await mkdtemp(path.join(plan.wasmPackage, ".optimize-"));
  const output = path.join(temporary, "web_wasm_bg.wasm");
  try {
    await optimize({ root: plan.root, input, output, binaryen: identity.tools.binaryen.version, commandRunner });
    const stat = await lstat(output);
    if (!stat.isFile() || stat.isSymbolicLink() || stat.size === 0) throw new Error("wasm-opt 未生成非空普通 WASM 文件");
    await rename(output, input);
  } finally { await rm(temporary, { recursive: true, force: true }); }
  await invalidateWasmPackageMetadata(plan.wasmPackage);
  const releaseCommand = { ...wasmCommand, args: [...wasmCommand.args], env: { ...wasmCommand.env, LIBOS_WASM_PANIC: identity.environment.LIBOS_WASM_PANIC, WASM_PACK_NO_OPT: null } };
  await produceWasmPackageMetadata({ root: plan.root, outDir: plan.wasmPackage, command: releaseCommand, sourceSnapshot });
  commands = plan.commands.slice(2);
  for (let index = 0; index < commands.length; index++) {
    const command = commands[index];
    process.stdout.write(`[frontend build] ${command.command} ${command.args.join(" ")}\n`);
    if (command.action === "copy-wasm") {
      const destination = path.join(plan.frontend, "wasm-pkg");
      await ensureDirectory(plan.root, plan.wasmPackage);
      await ensureDirectory(plan.root, destination);
      await rm(destination, { recursive: true });
      await cp(plan.wasmPackage, destination, { recursive: true, errorOnExist: true, force: false });
      const parallelCommands = commands.slice(index + 1, index + 3);
      const results = await Promise.allSettled(parallelCommands.map((parallelCommand) => {
        process.stdout.write(`[frontend build] ${parallelCommand.command} ${parallelCommand.args.join(" ")}\n`);
        return commandRunner(parallelCommand);
      }));
      const errors = results.flatMap((result, parallelIndex) => result.status === "rejected"
        ? [`${parallelCommands[parallelIndex].command}: ${result.reason?.message ?? String(result.reason)}`] : []);
      if (errors.length > 0) throw new AggregateError(errors, `parallel frontend build failed: ${errors.join("; ")}`);
      index += parallelCommands.length;
    } else await commandRunner(command);
  }
  const current = await captureIdentity({ root: plan.root, jobs, packageManager: plan.packageManager ?? "pnpm", pagesBase: plan.pagesBase, environment: process.env });
  if (JSON.stringify(current) !== JSON.stringify(identity)) throw new Error("frontend identity 在 package 构建期间漂移；未发布 dist 收据");
  await writeReceipt({ root: plan.root, distDirectory: plan.frontendDist, identity, startedAt, finishedAt: new Date().toISOString() });
}

export async function executeFrontendBuild(plan, options = {}) {
  if (plan.phase === undefined || plan.phase === "all") return executeAll(plan, options);
  return executeFrontendPhase(plan, plan.phase, options);
}

export async function main(arguments_, { root = rootDirectory, output = (message) => process.stdout.write(message), run = runBoundedCommand, timeoutMs = 300000 } = {}) {
  const options = parseFrontendArgs(arguments_);
  if (options.help) {
    output("Usage: node scripts/frontend-build.mjs [--jobs N] [--dry-run] [--phase compile|package|all] [--package-manager pnpm|corepack] [--pages-base /REPOSITORY/]\nBuild: pinned pnpm, Rust nightly, wasm-pack and Node; output: apps/web/dist.\n");
    return;
  }
  const plan = createFrontendPlan(options, { root });
  output(`[frontend build] jobs=${options.jobs}; phase=${plan.phase}; shared deadline=${plan.deadlineMs}ms; output=${plan.frontendDist}\n`);
  if (options.dryRun) {
    if (plan.phase === "compile") {
      const wasmCommand = plan.commands[1];
      const featuresIndex = wasmCommand.args.findIndex((arg) => arg === "--features" || arg.startsWith("--features="));
      const args = [...wasmCommand.args];
      args.splice(featuresIndex === -1 ? args.length : featuresIndex, 0, "--no-opt");
      output(`${plan.commands[0].command} ${plan.commands[0].args.join(" ")}\nwasm-pack ${args.join(" ")}\n`);
    } else if (plan.phase === "package") {
      output(`wasm-opt -O3 --enable-reference-types ${plan.wasmPackage}/web_wasm_bg.wasm\n`);
      for (const command of plan.commands.slice(2)) output(`${command.command} ${command.args.join(" ")}\n`);
    } else for (const command of plan.commands) output(`${command.command} ${command.args.join(" ")}\n`);
    return;
  }
  if (!Number.isInteger(timeoutMs) || timeoutMs < 6 || timeoutMs > plan.deadlineMs) throw new Error("frontend build deadline must be within 300000ms.");
  const started = performance.now();
  const reserveMs = Math.min(1000, Math.floor(timeoutMs / 3));
  let temporary;
  const hardTimer = setTimeout(() => {
    process.stderr.write(`[frontend build] total ${timeoutMs}ms deadline exhausted; cleanup not confirmed: ${temporary}\n`);
    process.exit(1);
  }, timeoutMs);
  try {
    temporary = await mkdtemp(path.join(tmpdir(), "stock-frontend-build-"));
    const remaining = Math.floor(timeoutMs - reserveMs - (performance.now() - started));
    if (remaining <= 1) throw new Error("frontend build preparation exhausted its shared execution deadline.");
    await run({ command: process.execPath, args: [fileURLToPath(import.meta.url), ...arguments_], cwd: root,
      env: { ...process.env, STOCK_FRONTEND_BUILD_WORKER: "1", STOCK_FRONTEND_SYSROOT_TEMP_ROOT: temporary }, timeoutMs: remaining,
      cleanupReserveMs: Math.min(reserveMs, Math.max(1, Math.floor(remaining / 3))) });
  } finally {
    try { if (temporary !== undefined) await rm(temporary, { recursive: true, force: true }); } finally { clearTimeout(hardTimer); }
  }
}

if (process.argv[1] !== undefined && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const arguments_ = process.argv.slice(2);
  const task = process.env.STOCK_FRONTEND_BUILD_WORKER === "1"
    ? executeFrontendBuild(createFrontendPlan(parseFrontendArgs(arguments_))) : main(arguments_);
  task.catch((error) => { process.stderr.write(`[frontend build] ${error.message}\n`); process.exitCode = 1; });
}
