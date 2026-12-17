#!/usr/bin/env node
/**
 * TLA+ 异步协议形式化模型检验入口（仅测试/验证期运行，零运行时开销）。
 *
 * 使用官方 tlaplus/tlaplus v1.8.0 的 tla2tools.jar（SHA256 锁定），
 * 并行运行所有正向模型（Safety + Liveness）与负向回归模型（验证 TLC 能抓出旧版竞态）。
 */
import { createHash } from "node:crypto";
import { spawn } from "node:child_process";
import { createWriteStream, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { Readable } from "node:stream";
import { pipeline } from "node:stream/promises";
import { fileURLToPath } from "node:url";

const __dirname = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(__dirname, "..", "..");
const TLA_DIR = join(REPO_ROOT, "specs", "tla");

const TLA2TOOLS_VERSION = "v1.8.0";
const TLA2TOOLS_URL = `https://github.com/tlaplus/tlaplus/releases/download/${TLA2TOOLS_VERSION}/tla2tools.jar`;
const TLA2TOOLS_SHA256 = "b6cd3c359d6b9f5ee8af6699fb8e0e87606cbbff644954fbe79fd8f4b68da6f7";
const DEFAULT_JAR_PATH = join(homedir(), ".cache", "tla2tools", `tla2tools-${TLA2TOOLS_VERSION}.jar`);

const CHECKS = [
  {
    name: "QuickTradingReservation (修复版 Safety + Liveness)",
    tla: "QuickTradingReservation.tla",
    cfg: "QuickTradingReservation.cfg",
    expectPass: true,
  },
  {
    name: "QuickTradingReservationBuggy (旧版 38.86 亿僵尸预占反例检测)",
    tla: "QuickTradingReservation.tla",
    cfg: "QuickTradingReservationBuggy.cfg",
    expectPass: false,
    expectedViolation: "NoZombieReservationWhenIdle",
  },
  {
    name: "PagesEngineLoader (修复版 Safety + Liveness)",
    tla: "PagesEngineLoader.tla",
    cfg: "PagesEngineLoader.cfg",
    expectPass: true,
  },
  {
    name: "PagesEngineLoaderBuggy (旧版重试覆盖反例检测)",
    tla: "PagesEngineLoader.tla",
    cfg: "PagesEngineLoaderBuggy.cfg",
    expectPass: false,
    expectedViolations: ["ReadyStateConsistent", "StaleAttemptCannotCorruptActive"],
  },
];

function sha256File(filePath) {
  const hash = createHash("sha256");
  hash.update(readFileSync(filePath));
  return hash.digest("hex");
}

async function ensureTlaJar() {
  const jarPath = process.env.TLA2TOOLS_JAR || DEFAULT_JAR_PATH;
  if (existsSync(jarPath)) {
    const actual = sha256File(jarPath);
    if (actual !== TLA2TOOLS_SHA256) {
      throw new Error(`tla2tools.jar SHA256 不匹配：期望 ${TLA2TOOLS_SHA256}，实际 ${actual}（路径：${jarPath}）`);
    }
    return jarPath;
  }

  mkdirSync(dirname(jarPath), { recursive: true });
  console.log(`[tla] 正在下载官方 tla2tools.jar (${TLA2TOOLS_VERSION}) 到 ${jarPath} ...`);
  const response = await fetch(TLA2TOOLS_URL);
  if (!response.ok || !response.body) {
    throw new Error(`下载 tla2tools.jar 失败：HTTP ${response.status}`);
  }
  const tmpFile = `${jarPath}.download-${process.pid}`;
  try {
    await pipeline(Readable.fromWeb(response.body), createWriteStream(tmpFile));
    const actual = sha256File(tmpFile);
    if (actual !== TLA2TOOLS_SHA256) {
      throw new Error(`下载的 tla2tools.jar SHA256 校验失败：期望 ${TLA2TOOLS_SHA256}，实际 ${actual}`);
    }
    const { renameSync } = await import("node:fs");
    renameSync(tmpFile, jarPath);
  } finally {
    if (existsSync(tmpFile)) rmSync(tmpFile, { force: true });
  }
  return jarPath;
}

function runTlcCheck(jarPath, check) {
  return new Promise((resolveRun, rejectRun) => {
    const metaDir = mkdtempSync(join(tmpdir(), "tlc-meta-"));
    const args = [
      "-XX:+UseParallelGC",
      "-cp",
      jarPath,
      "tlc2.TLC",
      "-workers",
      "auto",
      "-cleanup",
      "-noGenerateSpecTE",
      "-metadir",
      metaDir,
      "-config",
      join(TLA_DIR, check.cfg),
      join(TLA_DIR, check.tla),
    ];

    const start = Date.now();
    const child = spawn("java", args, { cwd: TLA_DIR, stdio: ["ignore", "pipe", "pipe"] });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk) => {
      stdout += String(chunk);
    });
    child.stderr.on("data", (chunk) => {
      stderr += String(chunk);
    });
    child.on("error", (err) => {
      rmSync(metaDir, { recursive: true, force: true });
      rejectRun(err);
    });
    child.on("close", (code) => {
      rmSync(metaDir, { recursive: true, force: true });
      const durationMs = Date.now() - start;
      const combined = `${stdout}\n${stderr}`;
      const statesMatch = combined.match(/(\d+)\s+states generated,\s+(\d+)\s+distinct states found/);
      const statesSummary = statesMatch ? `${statesMatch[1]} 生成 / ${statesMatch[2]} 去重状态` : "状态数未知";
      resolveRun({ check, code, durationMs, stdout, stderr, combined, statesSummary });
    });
  });
}

async function main() {
  const jarPath = await ensureTlaJar();
  const results = await Promise.all(CHECKS.map((check) => runTlcCheck(jarPath, check)));

  let failed = false;
  for (const res of results) {
    const { check, code, durationMs, combined, statesSummary } = res;
    if (check.expectPass) {
      if (code === 0 && combined.includes("Model checking completed. No error has been found.")) {
        console.log(`PASS  ${check.name} (${durationMs}ms, ${statesSummary})`);
      } else {
        failed = true;
        console.error(`FAIL  ${check.name} (exit=${code}, ${durationMs}ms)`);
        console.error(combined);
      }
    } else {
      const expectedList = check.expectedViolations ?? [check.expectedViolation];
      const matched = expectedList.find((inv) => combined.includes(`Invariant ${inv} is violated.`));
      if (code !== 0 && matched) {
        console.log(`PASS  ${check.name} -> 预期抓出反例 ${matched} (${durationMs}ms, ${statesSummary})`);
      } else {
        failed = true;
        console.error(`FAIL  ${check.name} 未按预期抓出反例 ${expectedList.join(" / ")} (exit=${code}, ${durationMs}ms)`);
        console.error(combined);
      }
    }
  }

  if (failed) {
    process.exitCode = 1;
  }
}

main().catch((err) => {
  console.error(`[tla] 运行失败：${err instanceof Error ? err.message : String(err)}`);
  process.exitCode = 1;
});
