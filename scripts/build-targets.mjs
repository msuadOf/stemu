import { spawn } from "node:child_process";
import { cp, copyFile, lstat, mkdir, mkdtemp, readdir, readlink, realpath, rename, rm, symlink } from "node:fs/promises";
import { availableParallelism } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { randomUUID } from "node:crypto";
import { planCell } from "./desktop/build-matrix.mjs";
import { runBoundedCommand } from "./run-with-deadline.mjs";
import { verifyWebReleaseWasm } from "./check-web-release-wasm.mjs";
import { createFrontendCommands } from "./frontend-build-plan.mjs";
import { executeWasmPackBuild } from "./wasm-pack-build.mjs";
import { wasmOptBin } from "./wasm-opt-bin.mjs";
import { withFrontendWasmSysroot } from "./frontend-wasm-sysroot.mjs";

const rootDirectory = path.resolve(import.meta.dirname, "..");
const targets = new Set(["desktop", "webui", "webui-server", "server"]);
const deadlineMs = 300000;

export function parseBuildArgs(arguments_, cpuCount = availableParallelism()) {
  if (arguments_.length === 0 || (arguments_.length === 1 && ["--help", "-h"].includes(arguments_[0]))) return { help: true };
  const target = arguments_[0];
  if (!targets.has(target)) throw new Error(`unknown target: ${target}; choose desktop|webui|webui-server|server.`);
  if (arguments_.length === 2 && ["--help", "-h"].includes(arguments_[1])) return { help: true };
  const options = { target, jobs: cpuCount, dryRun: false, help: false };
  const seen = new Set();
  for (let index = 1; index < arguments_.length; index += 1) {
    const argument = arguments_[index];
    if (seen.has(argument)) throw new Error(`duplicate option: ${argument}`);
    seen.add(argument);
    if (argument === "--dry-run") options.dryRun = true;
    else if (argument === "--compile-only") options.compileOnly = true;
    else if (["--jobs", "--output", "--frontend-dist"].includes(argument)) {
      const value = arguments_[++index];
      if (value === undefined || value.startsWith("--")) throw new Error(`${argument} requires a value.`);
      if (argument === "--jobs") {
        if (!/^[1-9][0-9]{0,5}$/.test(value)) throw new Error("--jobs must be a positive integer (maximum 999999).");
        options.jobs = Number(value);
      } else if (argument === "--frontend-dist") options.frontendDist = value;
      else options.output = value;
    } else throw new Error(`unknown argument: ${argument}`);
  }
  if (!Number.isSafeInteger(options.jobs) || options.jobs < 1) throw new Error("cannot detect CPU jobs; specify --jobs N.");
  if (target === "server" && options.frontendDist !== undefined) throw new Error("pure server does not accept --frontend-dist.");
  if (options.compileOnly && target !== "desktop") throw new Error("--compile-only is only supported for desktop.");
  if (options.compileOnly && options.output !== undefined) throw new Error("--compile-only does not publish an artifact or accept --output.");
  return options;
}

function hostName() {
  if (process.platform === "win32") return "windows";
  if (process.platform === "darwin") return "macos";
  if (process.platform === "linux") return "linux";
  throw new Error(`unsupported build host: ${process.platform}`);
}

function outputPath(root, target, output) {
  if (!targets.has(target)) throw new Error(`invalid artifact target: ${target}`);
  const base = path.join(root, "target/build-artifacts");
  const directory = output === undefined ? path.join(base, target) : path.resolve(root, output);
  if (path.dirname(directory) !== base || !/^[a-zA-Z0-9][a-zA-Z0-9_-]*$/.test(path.basename(directory))) {
    throw new Error("--output must be a direct child: target/build-artifacts/NAME.");
  }
  return directory;
}

export function createBuildPlan(options, { root = rootDirectory, host = hostName(), buildId = randomUUID(), nativeTarget = "<rustc-host>" } = {}) {
  if (!targets.has(options.target)) throw new Error(`invalid target: ${options.target}`);
  if (!["linux", "macos", "windows"].includes(host)) throw new Error(`unsupported host: ${host}`);
  if (!/^[a-zA-Z0-9_-]+$/.test(buildId)) throw new Error(`invalid build ID: ${buildId}`);
  const target = options.target;
  const work = path.join(root, "target/build-work", `${target}-${buildId}`);
  const cargoDirectory = path.join(root, "target/build-cache", target);
  const frontend = path.join(work, "apps/web");
  const frontendDist = options.frontendDist === undefined ? path.join(frontend, "dist") : path.resolve(root, options.frontendDist);
  if (options.frontendDist !== undefined) {
    const relative = path.relative(root, frontendDist);
    if (!relative || relative.startsWith("..") || path.isAbsolute(relative)) throw new Error("--frontend-dist must be inside the workspace.");
  }
  const wasmPackage = path.join(root, "apps/web-wasm/wasm-pack-output", buildId, "wasm/pkg");
  const env = { CARGO_BUILD_JOBS: String(options.jobs), CARGO_TARGET_DIR: cargoDirectory };
  const commands = [{ action: "native-target", command: "rustc", args: ["-vV"], cwd: root, env }];
  if (target !== "server" && options.frontendDist !== undefined) {
    commands.push({ action: "check-frontend", command: "check-frontend", args: [frontendDist], cwd: root, env });
  } else if (target !== "server") {
    commands.push(...createFrontendCommands({ root, host, jobs: options.jobs, frontend, wasmPackage, env, staged: true }));
  }
  let files;
  let startArgs;
  if (target === "desktop") {
    const native = planCell(host, host);
    if (!options.compileOnly) commands.push({ action: "clear-bundles", command: "clear-bundles", args: [path.join(cargoDirectory, nativeTarget, "release/bundle")], cwd: root, env });
    const tauriConfig = JSON.stringify({ build: { beforeBuildCommand: "", frontendDist } });
    commands.push(options.compileOnly ? {
      command: "cargo",
      args: ["build", "--locked", "--release", "-p", "stock-market-game", "--lib", "--features", "tauri/custom-protocol", "--target", nativeTarget, "--jobs", String(options.jobs)],
      cwd: path.join(root, "apps/desktop/src-tauri"), env: { ...env, TAURI_CONFIG: tauriConfig },
    } : {
      command: native.build.command,
      args: [...native.build.arguments, "--no-sign", ...(host === "macos" ? ["--no-binary-patching"] : []), "--target", nativeTarget, "--config", tauriConfig, "--", "--jobs", String(options.jobs), "--locked"],
      cwd: path.join(root, "apps/desktop/src-tauri"), env,
    });
    files = options.compileOnly ? [] : ["bundle/", ...(host === "macos" ? [] : ["portable/"]), "LICENSE"]; startArgs = [];
  } else {
    commands.push({ command: "cargo", args: ["build", "--locked", "--release", "-p", "server", "--bin", "server", "--jobs", String(options.jobs), "--target", nativeTarget, ...(target === "server" ? [] : ["--features", "web-ui"])], cwd: root, env });
    files = [host === "windows" ? "server.exe" : "server", ...(target === "server" ? [] : ["webui/"]), "LICENSE"];
    startArgs = ["--services", target === "webui-server" ? "all" : target];
  }
  return { target, host, buildId, compileOnly: options.compileOnly === true, jobs: options.jobs, deadlineMs, root, work, frontend, frontendDist, wasmPackage, wasmRoot: path.resolve(wasmPackage, "../.."), cargoDirectory, nativeTarget, commands, artifact: { directory: outputPath(root, target, options.output), files, startArgs },
    requirements: target === "server" ? "Build: Rust/Cargo only (use shell/batch for no Node). Deployment: native executable + LICENSE; no Node/Rust toolchain."
      : `Build: Node >=24.18.0, Rust; ${options.frontendDist === undefined ? "Corepack pnpm@11.19.0, nightly-2026-09-05 + rust-src/wasm32, wasm-pack." : "prebuilt UI (validated before native build), no pnpm/WASM rebuild."}${target === "desktop" ? ` ${planCell(host, host).prerequisites} ${planCell(host, host).restriction} Pinned Tauri CLI >=2.12.1 supports --no-sign; cached Cargo compilation, fresh bundles only. Dry-run does not validate native bundles.` : " Deployment: native executable + webui/ + LICENSE; no Node/Rust toolchain; not Vite preview."}` };
}

async function statIfExists(filename) {
  try { return await lstat(filename); } catch (error) {
    if (error.code === "ENOENT") return undefined;
    throw error;
  }
}

async function safeDirectories(root, directory) {
  const relative = path.relative(root, directory);
  if (!relative || relative.startsWith("..") || path.isAbsolute(relative)) throw new Error(`unsafe build directory: ${directory}`);
  let current = root;
  for (const component of relative.split(path.sep)) {
    current = path.join(current, component);
    let stat = await statIfExists(current);
    if (stat === undefined) {
      await mkdir(current);
      stat = await lstat(current);
    }
    if (stat.isSymbolicLink() || !stat.isDirectory()) throw new Error(`build directory is a symbolic link or non-directory: ${current}`);
  }
}

async function assertNewOutput(root, directory) {
  await safeDirectories(root, path.dirname(directory));
  if (await statIfExists(directory) !== undefined) throw new Error(`refusing existing output: ${directory}; choose --output target/build-artifacts/NAME for a fresh repeat build.`);
}

async function assertTree(source, directoryExpected, bundleRoot) {
  const stat = await lstat(source);
  if (stat.isSymbolicLink()) {
    if (bundleRoot === undefined) throw new Error(`artifact source must not be a symlink: ${source}`);
    const relative = path.relative(bundleRoot, await realpath(source));
    if (!relative || relative.startsWith("..") || path.isAbsolute(relative)) throw new Error(`bundle symlink escaped its root: ${source}`);
    if (path.isAbsolute(await readlink(source))) throw new Error(`absolute bundle symlink is not relocatable: ${source}`);
    return;
  }
  if (directoryExpected) {
    if (!stat.isDirectory()) throw new Error(`artifact directory missing: ${source}`);
    const entries = await readdir(source, { withFileTypes: true });
    if (entries.length === 0 && (bundleRoot === undefined || source === bundleRoot)) throw new Error(`artifact directory is empty: ${source}`);
    await Promise.all(entries.map((entry) => assertTree(path.join(source, entry.name), entry.isDirectory(), bundleRoot)));
  } else if (!stat.isFile() || (stat.size === 0 && bundleRoot === undefined)) throw new Error(`artifact file missing or empty: ${source}`);
}

class BuildArtifactPublisher {
  constructor(inputs) {
    this.inputs = inputs;
    this.directory = outputPath(inputs.root, inputs.target, inputs.output);
    this.stage = undefined;
  }

  async publish() {
    const { root, target, executable, desktopExecutable, webRoot, bundleRoot, host = hostName(), stageDirectory } = this.inputs;
    const directory = this.directory;
    await assertNewOutput(root, directory);
    const license = path.join(root, "LICENSE");
    await assertTree(license, false);
    let portableSource;
    if (target === "desktop") {
      await assertTree(bundleRoot, true, bundleRoot);
      if (host === "windows") portableSource = desktopExecutable;
      else if (host === "linux") {
        const images = (await readdir(path.join(bundleRoot, "appimage"))).filter((name) => name.endsWith(".AppImage"));
        if (images.length !== 1) throw new Error(`portable desktop requires exactly one AppImage; found ${images.length}.`);
        portableSource = path.join(bundleRoot, "appimage", images[0]);
      }
      if (host !== "macos") {
        if (portableSource === undefined) throw new Error("portable desktop executable is missing.");
        await assertTree(portableSource, false);
      }
    }
    else {
      await assertTree(executable, false);
      if (target !== "server") {
        await assertTree(webRoot, true);
        await assertTree(path.join(webRoot, "index.html"), false);
      }
    }
    this.stage = stageDirectory === undefined ? await mkdtemp(path.join(path.dirname(directory), `stage-${target}-`)) : stageDirectory;
    const stage = this.stage;
    if (stageDirectory !== undefined) await mkdir(stage);
    try {
      await copyFile(license, path.join(stage, "LICENSE"));
      if (target === "desktop") {
        await cp(bundleRoot, path.join(stage, "bundle"), { recursive: true, errorOnExist: true, force: false, verbatimSymlinks: true });
        if (portableSource !== undefined) {
          const portable = path.join(stage, "portable");
          await mkdir(portable);
          await copyFile(portableSource, path.join(portable, host === "windows" ? "stock-market-game.exe" : "stock-market-game.AppImage"));
          await copyFile(license, path.join(portable, "LICENSE"));
        }
      }
      else {
        await copyFile(executable, path.join(stage, host === "windows" ? "server.exe" : "server"));
        if (target !== "server") await cp(webRoot, path.join(stage, "webui"), { recursive: true, errorOnExist: true, force: false });
      }
      await assertNewOutput(root, directory);
      await rename(stage, directory);
      return directory;
    } finally {
      await rm(stage, { recursive: true, force: true });
    }
  }
}

export async function publishArtifact(inputs) {
  return new BuildArtifactPublisher(inputs).publish();
}

class BuildRun {
  constructor(plan, { options, context, borrowed = false, withSysroot = withFrontendWasmSysroot } = {}) {
    this.plan = plan;
    this.options = options;
    this.context = context;
    this.borrowed = borrowed;
    this.withSysroot = withSysroot;
    this.owned = [];
  }

  async prepare() {
    const plan = this.plan;
    const owned = this.owned;
    try {
      if (!plan.compileOnly) await assertNewOutput(plan.root, plan.artifact.directory);
      for (const directory of [plan.work, ...(plan.target === "server" ? [] : [plan.wasmRoot])]) {
        await safeDirectories(plan.root, path.dirname(directory));
        await mkdir(directory);
        owned.push(directory);
      }
    } catch (error) {
      await this.cleanup();
      throw error;
    }
  }

  async cleanup() {
    const owned = this.owned;
    this.owned = [];
    await Promise.all(owned.map((directory) => rm(directory, { recursive: true, force: true })));
  }

  async execute(commandRunner) {
    if (!this.borrowed) await this.prepare();
    try {
      await this.executePrepared(commandRunner);
    } finally {
      await this.cleanup();
    }
  }

  async executePrepared(commandRunner) {
    const { options, context } = this;
    let plan = this.plan;
    const probe = await commandRunner(plan.commands[0]);
    const host = /^host: ([a-zA-Z0-9_-]+)$/m.exec(probe);
    if (host === null) throw new Error("rustc -vV did not report a valid native host; no artifact published.");
    this.plan = plan = createBuildPlan(options, { ...context, buildId: plan.buildId, nativeTarget: host[1] });
    await safeDirectories(plan.root, plan.cargoDirectory);
    if (plan.target !== "server" && options.frontendDist === undefined) {
      await safeDirectories(plan.root, path.join(plan.cargoDirectory, "wasm"));
      await safeDirectories(plan.root, path.dirname(plan.wasmPackage));
    }
    for (const command of plan.commands.slice(1)) {
      process.stdout.write(`[build ${plan.target}] jobs=${plan.jobs} (cd ${command.cwd} && ${[command.command, ...command.args].join(" ")})\n`);
      if (command.action === "check-frontend") {
        let parent = plan.root;
        for (const component of path.relative(plan.root, plan.frontendDist).split(path.sep)) {
          parent = path.join(parent, component);
          const stat = await lstat(parent);
          if (stat.isSymbolicLink() || !stat.isDirectory()) throw new Error(`prebuilt frontend has a symbolic-link or non-directory parent: ${parent}`);
        }
        await assertTree(plan.frontendDist, true);
        await assertTree(path.join(plan.frontendDist, "index.html"), false);
        await verifyWebReleaseWasm(plan.frontendDist);
      } else if (command.action === "clear-bundles") {
        const bundle = command.args[0];
        await safeDirectories(plan.root, path.dirname(bundle));
        const stat = await statIfExists(bundle);
        if (stat !== undefined && (stat.isSymbolicLink() || !stat.isDirectory())) throw new Error(`unsafe cached bundle directory: ${bundle}`);
        await rm(bundle, { recursive: true, force: true });
      } else if (command.action === "stage-frontend") await stageFrontend(plan);
      else if (command.command === "wasm-pack") await this.withSysroot(command, (configured) => executeWasmPackBuild(plan.root, configured, commandRunner), { tempRoot: plan.work });
      else await commandRunner(command);
    }
    if (plan.compileOnly) {
      process.stdout.write(`[build desktop] native library cache prepared; binary linking/bundling is a separate stage; no distribution published.\n`);
      return;
    }
    await publishArtifact({ root: plan.root, target: plan.target, host: plan.host, output: plan.artifact.directory, stageDirectory: path.join(plan.work, "artifact"),
      executable: path.join(plan.cargoDirectory, plan.nativeTarget, "release", plan.host === "windows" ? "server.exe" : "server"),
      desktopExecutable: path.join(plan.cargoDirectory, plan.nativeTarget, "release", "stock-market-game.exe"),
      webRoot: plan.frontendDist, bundleRoot: path.join(plan.cargoDirectory, plan.nativeTarget, "release/bundle") });
    process.stdout.write(`[build ${plan.target}] published ${plan.artifact.directory}\n`);
  }
}

export async function stageFrontend(plan) {
  const source = path.join(plan.root, "apps/web");
  await mkdir(plan.frontend, { recursive: true });
  const stagedLibos = path.join(plan.work, "packages/libos");
  const libos = path.join(plan.root, "packages/libos");
  await cp(path.join(libos, "browser"), path.join(stagedLibos, "browser"), { recursive: true });
  await mkdir(path.join(stagedLibos, "tools"), { recursive: true });
  for (const filename of ["pal-instance-glue.mjs", "pal-instance-glue.d.mts"]) {
    await copyFile(path.join(libos, "tools", filename), path.join(stagedLibos, "tools", filename));
  }
  const entries = await readdir(source, { withFileTypes: true });
  await Promise.all(entries.filter(({ name }) => !["node_modules", "dist", "build", "wasm-pkg", "wasm-diagnostics-pkg"].includes(name) && !name.startsWith(".env")).map(({ name }) =>
    cp(path.join(source, name), path.join(plan.frontend, name), { recursive: true, dereference: true })));
  const modules = path.join(plan.frontend, "node_modules");
  await mkdir(modules);
  const dependencies = await readdir(path.join(source, "node_modules"), { withFileTypes: true });
  await Promise.all(dependencies.filter(({ name }) => !name.startsWith(".")).map(async ({ name }) => {
    const actual = await realpath(path.join(source, "node_modules", name));
    await symlink(actual, path.join(modules, name), process.platform === "win32" ? "junction" : "dir");
  }));
  await cp(plan.wasmPackage, path.join(plan.frontend, "wasm-pkg"), { recursive: true, errorOnExist: true, force: false });
  await copyFile(path.join(plan.root, "LICENSE"), path.join(plan.work, "LICENSE"));
}

function compilerEnvironment(overrides) {
  const environment = { ...process.env, ...overrides };
  for (const name of ["VITE_ENGINE_HOST", "VITE_REMOTE_BASE_URL", "VITE_REMOTE_TOKEN"]) delete environment[name];
  return environment;
}

export async function executeBuildCommand(command) {
  const environment = compilerEnvironment(command.env);
  if (command.command === "wasm-pack") {
    // wasm-pack otherwise falls back to an unpinned downloaded optimizer.
    const bin = await wasmOptBin(command.cwd);
    environment.PATH = bin + path.delimiter + environment.PATH;
  }
  return new Promise((resolve, reject) => {
    const capture = command.action === "native-target";
    const child = spawn(command.command, command.args, { cwd: command.cwd, env: environment, stdio: capture ? ["ignore", "pipe", "inherit"] : "inherit", windowsHide: true, detached: false });
    let stdout = "";
    if (capture) child.stdout.on("data", (chunk) => { stdout += chunk; });
    child.once("error", (error) => reject(new Error(`cannot start ${command.command}: ${error.message}; repair the build prerequisites.`)));
    child.once("close", (code, signal) => code === 0 ? resolve(stdout) : reject(new Error(`${command.command} failed: ${code === null ? signal : `exit ${code}`}; no artifact published.`)));
  });
}

export async function executeBuild(options, { commandRunner = executeBuildCommand, prepared = false, withSysroot = withFrontendWasmSysroot, ...context } = {}) {
  const run = new BuildRun(createBuildPlan(options, context), { options, context, borrowed: prepared, withSysroot });
  return run.execute(commandRunner);
}

export async function superviseBuild(plan, arguments_, { run = runBoundedCommand, timeoutMs = deadlineMs } = {}) {
  if (!Number.isInteger(timeoutMs) || timeoutMs < 6 || timeoutMs > deadlineMs) throw new Error("build deadline must be within 300000ms.");
  const started = performance.now();
  const reserveMs = Math.min(1000, Math.floor(timeoutMs / 3));
  const hardTimer = setTimeout(() => {
    process.stderr.write(`[build] total ${timeoutMs}ms deadline exhausted; cleanup not confirmed: ${plan.work}, ${plan.wasmRoot}\n`);
    process.exit(1);
  }, timeoutMs);
  const buildRun = new BuildRun(plan);
  try {
    await buildRun.prepare();
    const remaining = Math.floor(timeoutMs - reserveMs - (performance.now() - started));
    if (remaining <= 1) throw new Error("build preparation exhausted its shared execution deadline.");
    await run({ command: process.execPath, args: [path.join(plan.root, "scripts/build-targets-worker.mjs"), ...arguments_], cwd: plan.root, timeoutMs: remaining,
      cleanupReserveMs: Math.min(reserveMs, Math.max(1, Math.floor(remaining / 3))),
      env: compilerEnvironment({ STOCK_TARGET_BUILD_ID: plan.buildId }) });
  } finally {
    try { await buildRun.cleanup(); } finally { clearTimeout(hardTimer); }
  }
}

function printPlan(plan, dryRun, output) {
  output(`Target: ${plan.target}; native host: ${plan.host}; jobs=${plan.jobs}; shared deadline=300000ms.\n${plan.requirements}\n`);
  output("Native target: <rustc-host> is resolved from rustc -vV at execution; explicit --target overrides Cargo build.target configuration. Dry-run does not probe the Rust toolchain.\n");
  for (const command of plan.commands) output(`Command: ${Object.entries(command.env).map(([name, value]) => `${name}=${JSON.stringify(value)}`).join(" ")} (cd ${JSON.stringify(command.cwd)} && ${[command.command, ...command.args].map((value) => /\s/.test(value) ? JSON.stringify(value) : value).join(" ")})\n`);
  output(plan.compileOnly ? "Artifact: none (--compile-only prepares the native cache, without bundling/publishing).\n" : `Artifact: ${plan.artifact.directory}: ${plan.artifact.files.join(" + ")}\n`);
  if (plan.target !== "desktop") output(`Start: ${path.join(plan.artifact.directory, plan.artifact.files[0])} ${plan.artifact.startArgs.join(" ")}${plan.target === "server" ? "" : " (default --web-root: executable directory/webui)"}\n`);
  output(`Default existing outputs are refused; --output target/build-artifacts/NAME creates a new clean package.\nMode: ${dryRun ? "dry-run (no build commands executed; no artifact created)" : "supervised build; compilation only, CI regression unchanged"}.\n`);
}

export async function main(arguments_, { root = rootDirectory, host = hostName(), output = (message) => process.stdout.write(message), run = runBoundedCommand } = {}) {
  const options = parseBuildArgs(arguments_);
  if (options.help) {
    output("Usage: scripts/build.sh|build.bat <desktop|webui|webui-server|server> [--jobs N] [--dry-run] [--output target/build-artifacts/NAME] [--frontend-dist WORKSPACE_DIR] [--compile-only (desktop)]\nServer shell/batch routes need no Node. Native unsigned bundles only; build deadline 300000ms; no regression coupling.\n"); return;
  }
  const buildId = randomUUID();
  const plan = createBuildPlan(options, { root, host, buildId });
  printPlan(plan, options.dryRun, output);
  if (!options.dryRun) await superviseBuild(plan, arguments_, { run });
}

if (process.argv[1] !== undefined && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2)).catch((error) => { process.stderr.write(`[build] ${error.message}\n`); process.exitCode = 1; });
}
