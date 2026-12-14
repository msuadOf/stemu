import { createHash } from "node:crypto";
import { lstat, readFile, readdir, rm, writeFile } from "node:fs/promises";
import path from "node:path";
import { pathToFileURL } from "node:url";

export const WASM_PACKAGE_METADATA_FILENAMES = Object.freeze([
  "wasm-build-provenance.json",
  "verified-restore-capability.json",
]);
export const WASM_RESTORE_REQUIRED_EXPORTS = Object.freeze([
  "restore_json",
  "facade_slot_init_for_restore_json",
  "restore_prepared",
  "clear_prepared_restore",
  "commit_session_replacement",
  "prepare_session_replacement", "fence_session_replacement",
  "market_publisher_bind",
  "market_publisher_hold",
  "market_publisher_start",
  "market_publisher_flushed",
  "market_archive_attach",
  "market_archive_detach",
  "market_archive_latest",
  "market_archive_cold",
  "market_archive_receipt",
  "market_archive_failed",
  "market_archive_finish",
  "market_archive_tombstone",
  "market_archive_bind_tombstone",
  "market_archive_signal",
  "market_archive_take",
  "market_archive_write_result",
  "market_archive_release",
  "world_runtime_abi_version",
  "init_wasm_wait",
  "wasm_wait_abort_layout",
  "wasm_wait_death_layout",
  "wasm_tombstone_init_primary",
  "wasm_tombstone_bind_ingress",
  "wasm_tombstone_bind_publisher",
  "market_publisher_signal",
  "market_publisher_take",
  "market_publisher_resume",
  "market_publisher_ack",
  "market_publisher_release",
  "market_runner_enable",
  "market_runner_set_running",
  "market_runner_set_speed",
  "market_runner_set_pause",
  "market_runner_turn",
  "market_runner_speed_metrics",
  "market_runner_step_once",
  "market_runner_end_civil",
  "market_runner_observer_baseline",
  "market_runner_flush_runtime_sync",
  "market_runner_control_signal",
  "market_runner_command_consumed",
  "shutdown_session",
  "start_wasm_reclaimer",
  "close_wasm_reclaimer",
]);
const TOOLCHAIN = "nightly-2026-09-05";
const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");
const jsonBytes = (value) => Buffer.from(`${JSON.stringify(value, null, 2)}\n`, "utf8");
const exactKeys = (value, keys) => value !== null && typeof value === "object" && !Array.isArray(value)
  && Object.keys(value).length === keys.length && keys.every((key) => Object.hasOwn(value, key));
const WASM_PACKAGE_MAIN_FILES = Object.freeze(["web_wasm_bg.wasm", "web_wasm.js", "web_wasm.d.ts"]);

function fail(message) { throw new Error(`WASM package metadata invalid: ${message}`); }

export function resolveWasmBuildConfig(command, environment = {}) {
  const configured = (key, fallback) => {
    if (command?.env !== null && typeof command?.env === "object" && Object.hasOwn(command.env, key)) return command.env[key];
    if (environment !== null && typeof environment === "object" && Object.hasOwn(environment, key)) return environment[key];
    return fallback;
  };
  const panic = configured("LIBOS_WASM_PANIC", "unwind");
  const wasmPackNoOpt = configured("WASM_PACK_NO_OPT", null);
  if (!["abort", "unwind"].includes(panic)) fail("LIBOS_WASM_PANIC must be abort or unwind");
  if (wasmPackNoOpt !== null && typeof wasmPackNoOpt !== "string") fail("WASM_PACK_NO_OPT must be a string or null");
  return { panic, wasmPackNoOpt };
}

export function isDefaultFeaturesRelease(command) {
  return command.args.includes("--release") && !command.args.some((arg) =>
    arg === "--features" || arg.startsWith("--features=") || arg.startsWith("-F")
    || arg === "--no-default-features" || arg === "--all-features");
}

export function publicGlueFunctions(ts, source) {
  const tree = ts.createSourceFile("web_wasm.js", source, ts.ScriptTarget.Latest, true, ts.ScriptKind.JS);
  if (tree.parseDiagnostics.length !== 0) fail("generated glue AST parsing failed");
  const functions = new Set();
  const exported = new Set();
  const hasExport = (node) => node.modifiers?.some((modifier) => modifier.kind === ts.SyntaxKind.ExportKeyword) === true;
  for (const node of tree.statements) {
    if (ts.isFunctionDeclaration(node) && node.name !== undefined) {
      functions.add(node.name.text);
      if (hasExport(node)) exported.add(node.name.text);
    } else if (ts.isVariableStatement(node)) {
      for (const declaration of node.declarationList.declarations) {
        if (ts.isIdentifier(declaration.name) && declaration.initializer !== undefined
            && (ts.isArrowFunction(declaration.initializer) || ts.isFunctionExpression(declaration.initializer))) {
          functions.add(declaration.name.text);
          if (hasExport(node)) exported.add(declaration.name.text);
        }
      }
    }
  }
  for (const node of tree.statements) {
    if (!ts.isExportDeclaration(node)) continue;
    if (node.moduleSpecifier !== undefined || node.exportClause === undefined || !ts.isNamedExports(node.exportClause)) {
      fail("generated glue contains unsupported re-export; refusing to infer public functions");
    }
    for (const entry of node.exportClause.elements) {
      const local = entry.propertyName === undefined ? entry.name.text : entry.propertyName.text;
      if (functions.has(local)) exported.add(entry.name.text);
    }
  }
  return [...exported].sort();
}

async function rustSourcePaths(root) {
  const paths = new Set([
    "Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".cargo/config.toml",
    "apps/web-wasm/Cargo.toml", "apps/web-wasm/.cargo/config.toml", "apps/web-wasm/build.rs",
    "packages/engine/Cargo.toml", "packages/engine/build.rs",
    "packages/libos/Cargo.toml", "packages/libos/build.rs",
  ]);
  for (const optional of ["apps/web-wasm/build.rs", "packages/engine/build.rs", "packages/libos/build.rs"]) {
    try { await lstat(path.join(root, optional)); } catch (error) { if (error.code === "ENOENT") paths.delete(optional); else throw error; }
  }
  for (const directory of ["apps/web-wasm/src", "packages/engine/src", "packages/libos/src"]) {
    const visit = async (relative) => {
      const entries = await readdir(path.join(root, relative), { withFileTypes: true });
      entries.sort((a, b) => a.name < b.name ? -1 : a.name > b.name ? 1 : 0);
      for (const entry of entries) {
        const child = path.posix.join(relative, entry.name);
        if (entry.isSymbolicLink()) fail(`Rust source closure contains a symbolic link: ${child}`);
        if (entry.isDirectory()) await visit(child);
        else if (entry.isFile() && (entry.name.endsWith(".rs") || entry.name === "Cargo.toml" || entry.name === "build.rs")) paths.add(child);
      }
    };
    await visit(directory);
  }
  return [...paths].sort();
}

export async function captureWasmBuildSourceIdentity(root) {
  const rows = [];
  for (const relative of await rustSourcePaths(root)) {
    const filename = path.join(root, relative);
    const metadata = await lstat(filename);
    if (!metadata.isFile() || metadata.isSymbolicLink()) fail(`Rust source input is not a regular file: ${relative}`);
    rows.push({ path: relative, sha256: sha256(await readFile(filename)) });
  }
  return Object.freeze(rows.map((row) => Object.freeze(row)));
}

export function wasmBuildSourceSha256(rows) {
  return sha256(jsonBytes(rows));
}

async function loadTypeScript() {
  const filename = path.resolve(import.meta.dirname, "../apps/web/node_modules/typescript/lib/typescript.js");
  const imported = await import(pathToFileURL(filename));
  return imported.default === undefined ? imported : imported.default;
}

export async function invalidateWasmPackageMetadata(outDir) {
  for (const name of WASM_PACKAGE_METADATA_FILENAMES) {
    const filename = path.join(outDir, name);
    let metadata;
    try { metadata = await lstat(filename); } catch (error) { if (error.code === "ENOENT") continue; throw error; }
    if (!metadata.isFile() || metadata.isSymbolicLink() || metadata.nlink !== 1) fail(`refusing to invalidate aliased metadata file: ${filename}`);
    await rm(filename);
  }
}

async function actualWasmPackageExports(wasm, glue, typescript) {
  const rawExports = WebAssembly.Module.exports(new WebAssembly.Module(wasm))
    .filter((entry) => entry.kind === "function").map((entry) => entry.name);
  const glueSet = new Set(publicGlueFunctions(typescript ?? await loadTypeScript(), glue.toString("utf8")));
  return rawExports.filter((name) => glueSet.has(name)).sort();
}

export async function produceWasmPackageMetadata({ root, outDir, command, sourceSnapshot }) {
  if (!path.isAbsolute(root) || !path.isAbsolute(outDir)) fail("root and outDir must be absolute paths");
  if (!Array.isArray(sourceSnapshot) || sourceSnapshot.length === 0) fail("missing pre-build Rust source snapshot");
  if (command?.command !== "wasm-pack" || command.env?.RUSTUP_TOOLCHAIN !== TOOLCHAIN) fail(`actual wasm-pack command must pin RUSTUP_TOOLCHAIN=${TOOLCHAIN}`);
  if (!isDefaultFeaturesRelease(command)) {
    fail("metadata is produced only for release builds with default features");
  }
  const currentSnapshot = await captureWasmBuildSourceIdentity(root);
  if (JSON.stringify(currentSnapshot) !== JSON.stringify(sourceSnapshot)) fail("Rust source closure changed during wasm-pack build");
  const wasm = await readFile(path.join(outDir, "web_wasm_bg.wasm"));
  const glue = await readFile(path.join(outDir, "web_wasm.js"));
  if (wasm.length === 0 || glue.length === 0) fail("actual package WASM and glue must be non-empty regular files");
  const exports = await actualWasmPackageExports(wasm, glue);
  for (const required of WASM_RESTORE_REQUIRED_EXPORTS) if (!exports.includes(required)) fail(`actual WASM and glue lack required public function ${required}`);
  const sourceSha256 = wasmBuildSourceSha256(sourceSnapshot);
  const provenance = {
    kind: "wasm-build-provenance",
    sourceSha256,
    wasmSha256: sha256(wasm),
    glueSha256: sha256(glue),
    profile: "release",
    toolchain: command.env.RUSTUP_TOOLCHAIN,
    buildConfig: resolveWasmBuildConfig(command),
  };
  const provenanceBytes = jsonBytes(provenance);
  const capability = {
    kind: "verified-package",
    wasmSha256: provenance.wasmSha256,
    glueSha256: provenance.glueSha256,
    sourceSha256,
    buildManifestSha256: sha256(provenanceBytes),
    exports,
  };
  const capabilityBytes = jsonBytes(capability);
  const provenancePath = path.join(outDir, WASM_PACKAGE_METADATA_FILENAMES[0]);
  const capabilityPath = path.join(outDir, WASM_PACKAGE_METADATA_FILENAMES[1]);
  await writeFile(provenancePath, provenanceBytes, { flag: "wx" });
  try {
    await writeFile(capabilityPath, capabilityBytes, { flag: "wx" });
  } catch (error) {
    const { rm } = await import("node:fs/promises");
    await rm(provenancePath);
    throw error;
  }
  return { provenance, capability, provenanceBytes, capabilityBytes, provenancePath, capabilityPath };
}

export function parseWasmPackageMetadata(provenanceBytes, capabilityBytes) {
  const provenanceRaw = Buffer.from(provenanceBytes);
  const capabilityRaw = Buffer.from(capabilityBytes);
  let provenance;
  let capability;
  try {
    provenance = JSON.parse(provenanceRaw.toString("utf8"));
    capability = JSON.parse(capabilityRaw.toString("utf8"));
  } catch (error) { fail(`metadata JSON parsing failed: ${error.message}`); }
  if (!exactKeys(provenance, ["kind", "sourceSha256", "wasmSha256", "glueSha256", "profile", "toolchain", "buildConfig"])
      || provenance.kind !== "wasm-build-provenance" || provenance.profile !== "release" || provenance.toolchain !== TOOLCHAIN
      || !exactKeys(provenance.buildConfig, ["panic", "wasmPackNoOpt"])
      || !["abort", "unwind"].includes(provenance.buildConfig.panic)
      || !(provenance.buildConfig.wasmPackNoOpt === null || typeof provenance.buildConfig.wasmPackNoOpt === "string")) fail("provenance schema or build identity mismatch");
  if (!exactKeys(capability, ["kind", "wasmSha256", "glueSha256", "sourceSha256", "buildManifestSha256", "exports"])
      || capability.kind !== "verified-package" || !Array.isArray(capability.exports)) fail("capability schema mismatch");
  const hex = /^[a-f0-9]{64}$/;
  for (const value of [provenance.sourceSha256, provenance.wasmSha256, provenance.glueSha256,
    capability.sourceSha256, capability.wasmSha256, capability.glueSha256, capability.buildManifestSha256]) {
    if (typeof value !== "string" || !hex.test(value)) fail("identity hash is malformed");
  }
  if (capability.sourceSha256 !== provenance.sourceSha256 || capability.wasmSha256 !== provenance.wasmSha256
      || capability.glueSha256 !== provenance.glueSha256 || capability.buildManifestSha256 !== sha256(provenanceRaw)) fail("metadata identities do not match the provenance bytes");
  if (capability.exports.some((name) => typeof name !== "string")
      || new Set(capability.exports).size !== capability.exports.length
      || capability.exports.some((name, index) => index > 0 && capability.exports[index - 1] > name)
      || WASM_RESTORE_REQUIRED_EXPORTS.some((name) => !capability.exports.includes(name))) fail("capability exports are malformed or missing required public functions");
  return { provenance, capability, provenanceBytes: provenanceRaw, capabilityBytes: capabilityRaw };
}

export async function readWasmPackageMetadata(packageDirectory) {
  const [provenanceBytes, capabilityBytes] = await Promise.all(WASM_PACKAGE_METADATA_FILENAMES.map((name) => readFile(path.join(packageDirectory, name))));
  return parseWasmPackageMetadata(provenanceBytes, capabilityBytes);
}

async function readReusablePackageFile(filename) {
  let metadata;
  try { metadata = await lstat(filename); } catch (error) {
    if (error.code === "ENOENT" || error.code === "ENOTDIR") return undefined;
    throw error;
  }
  if (!metadata.isFile() || metadata.isSymbolicLink()) return undefined;
  try { return await readFile(filename); } catch (error) {
    if (error.code === "ENOENT" || error.code === "ENOTDIR") return undefined;
    throw error;
  }
}

function tomlSection(text, sectionName) {
  let current;
  const values = new Map();
  for (const rawLine of text.split(/\r?\n/)) {
    const line = rawLine.replace(/\s+#.*$/, "").trim();
    if (line.length === 0) continue;
    const header = line.match(/^\[([^\]]+)\]$/);
    if (header !== null) { current = header[1].trim(); continue; }
    if (current !== sectionName) continue;
    const assignment = line.match(/^([A-Za-z0-9_.-]+)\s*=\s*(.+)$/);
    if (assignment === null) continue;
    const value = assignment[2].trim();
    if (value.startsWith('"') && value.endsWith('"')) values.set(assignment[1], JSON.parse(value));
    else if (value.startsWith("'") && value.endsWith("'")) values.set(assignment[1], value.slice(1, -1));
    else values.set(assignment[1], value);
  }
  return values;
}

async function cargoPackageIdentity(root) {
  const crateBytes = await readReusablePackageFile(path.join(root, "apps/web-wasm/Cargo.toml"));
  if (crateBytes === undefined) fail("Cargo.toml is missing");
  const crate = tomlSection(crateBytes.toString("utf8"), "package");
  let version = crate.get("version");
  if (version === "{ workspace = true }" || crate.get("version.workspace") === "true") {
    const workspaceBytes = await readReusablePackageFile(path.join(root, "Cargo.toml"));
    if (workspaceBytes === undefined) fail("workspace Cargo.toml is missing");
    version = tomlSection(workspaceBytes.toString("utf8"), "workspace.package").get("version");
  }
  if (typeof crate.get("name") !== "string" || typeof version !== "string") fail("Cargo.toml package name/version is missing");
  return { name: crate.get("name"), version };
}

function validatePackageJson(bytes, cargoPackage) {
  let value;
  try { value = JSON.parse(bytes.toString("utf8")); } catch (error) { fail(`package.json JSON parsing failed: ${error.message}`); }
  if (value === null || typeof value !== "object" || Array.isArray(value)) fail("package.json must be an object");
  if (value.name !== cargoPackage.name || value.version !== cargoPackage.version) fail("package.json name/version does not match Cargo.toml");
  if (value.type !== "module" || value.main !== "web_wasm.js" || value.types !== "web_wasm.d.ts") fail("package.json module entry points are invalid");
  if (!Array.isArray(value.files) || WASM_PACKAGE_MAIN_FILES.some((name) => !value.files.includes(name))) fail("package.json files must include the three main artifacts");
}

function declarationExports(ts, bytes, filename) {
  const source = bytes.toString("utf8");
  if (source.trim().length === 0) fail(`${filename} is empty`);
  const tree = ts.createSourceFile(filename, source, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS);
  if (tree.parseDiagnostics.length !== 0) fail(`${filename} AST parsing failed`);
  const names = new Set();
  const exported = (node) => node.modifiers?.some((modifier) => modifier.kind === ts.SyntaxKind.ExportKeyword) === true;
  for (const node of tree.statements) {
    if (exported(node) && (ts.isFunctionDeclaration(node) || ts.isClassDeclaration(node) || ts.isInterfaceDeclaration(node) || ts.isTypeAliasDeclaration(node)) && node.name !== undefined) names.add(node.name.text);
    if (exported(node) && ts.isVariableStatement(node)) {
      for (const declaration of node.declarationList.declarations) if (ts.isIdentifier(declaration.name)) names.add(declaration.name.text);
    }
    if (ts.isExportDeclaration(node) && node.exportClause !== undefined && ts.isNamedExports(node.exportClause)) {
      for (const entry of node.exportClause.elements) names.add(entry.name.text);
    }
  }
  return names;
}

export async function verifyReusableWasmPackage({ root, outDir, command, environment = process.env }) {
  const miss = (reason) => ({ reused: false, reason });
  if (command?.command !== "wasm-pack" || !isDefaultFeaturesRelease(command) || command.env?.RUSTUP_TOOLCHAIN !== TOOLCHAIN) {
    return miss("WASM package reuse requires a default-feature release with the pinned nightly toolchain");
  }
  const requiredFiles = new Map([...WASM_PACKAGE_METADATA_FILENAMES, "package.json", ...WASM_PACKAGE_MAIN_FILES, "web_wasm_bg.wasm.d.ts", "LICENSE"]
    .map((name) => [name, path.join(outDir, name)]));
  const packageBytes = new Map();
  for (const [name, filename] of requiredFiles) {
    const bytes = await readReusablePackageFile(filename);
    if (bytes === undefined) return miss(`WASM package is missing ${name}`);
    packageBytes.set(name, bytes);
  }
  let metadata;
  try {
    metadata = parseWasmPackageMetadata(packageBytes.get(WASM_PACKAGE_METADATA_FILENAMES[0]), packageBytes.get(WASM_PACKAGE_METADATA_FILENAMES[1]));
  } catch (error) { return miss(`WASM package metadata is invalid: ${error.message}`); }
  let buildConfig;
  try { buildConfig = resolveWasmBuildConfig(command, environment); } catch (error) { return miss(`WASM package build config is invalid: ${error.message}`); }
  if (JSON.stringify(buildConfig) !== JSON.stringify(metadata.provenance.buildConfig)) return miss("WASM package build config drifted");
  let sourceRows;
  try { sourceRows = await captureWasmBuildSourceIdentity(root); } catch (error) {
    if (error.code === "ENOENT" || error.code === "ENOTDIR") return miss(`Rust source closure is missing: ${error.message}`);
    throw error;
  }
  if (metadata.provenance.sourceSha256 !== wasmBuildSourceSha256(sourceRows)) return miss("Rust build source identity drifted");
  const wasm = packageBytes.get("web_wasm_bg.wasm");
  const glue = packageBytes.get("web_wasm.js");
  if (wasm.length === 0 || glue.length === 0) return miss("WASM package contains empty WASM or glue");
  if (sha256(wasm) !== metadata.provenance.wasmSha256 || sha256(wasm) !== metadata.capability.wasmSha256) return miss("WASM package WASM bytes drifted");
  if (sha256(glue) !== metadata.provenance.glueSha256 || sha256(glue) !== metadata.capability.glueSha256) return miss("WASM package glue bytes drifted");
  let actualExports;
  const typescript = await loadTypeScript();
  try { actualExports = await actualWasmPackageExports(wasm, glue, typescript); } catch (error) {
    return miss(`WASM package exports cannot be verified: ${error.message}`);
  }
  if (JSON.stringify(actualExports) !== JSON.stringify(metadata.capability.exports)) return miss("WASM package exports drifted");
  if (WASM_RESTORE_REQUIRED_EXPORTS.some((name) => !actualExports.includes(name))) return miss("WASM package lacks required public functions");
  try {
    const cargoPackage = await cargoPackageIdentity(root);
    validatePackageJson(packageBytes.get("package.json"), cargoPackage);
    for (const filename of ["web_wasm.d.ts", "web_wasm_bg.wasm.d.ts"]) {
      const exportedNames = declarationExports(typescript, packageBytes.get(filename), filename);
      const missing = metadata.capability.exports.filter((name) => !exportedNames.has(name));
      if (missing.length > 0) return miss(`${filename} lacks capability exports: ${missing.join(", ")}`);
    }
  } catch (error) {
    if (error.code !== undefined) throw error;
    return miss(`WASM package manifest/declarations are invalid: ${error.message}`);
  }
  const rootLicense = await readReusablePackageFile(path.join(root, "LICENSE"));
  if (rootLicense === undefined) return miss("WASM package is missing root LICENSE");
  if (!rootLicense.equals(packageBytes.get("LICENSE"))) return miss("WASM package LICENSE bytes drifted");
  return { reused: true };
}
