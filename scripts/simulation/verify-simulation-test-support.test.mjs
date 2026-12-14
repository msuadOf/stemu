import { prepareWorkspacePaths } from "../workspace-paths.mjs";
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { mkdtemp, rm } from "node:fs/promises";
import path from "node:path";
import { promisify } from "node:util";
import { fileURLToPath } from "node:url";
import { it } from "node:test";

const execFileAsync = promisify(execFile);
const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const { processTmpDir: TEMP_PARENT } = await prepareWorkspacePaths({ sourceRoot: REPO_ROOT, scope: "simulation-acceptance" });

it("a failed prepare deadline does not poison a later capture in the same process", { timeout: 10_000 }, async () => {
  const tempRoot = await mkdtemp(path.join(TEMP_PARENT, "verify-simulation-test-support-"));
  try {
    const script = `
      import assert from "node:assert/strict";
      import path from "node:path";
      process.env.TMPDIR = ${JSON.stringify(tempRoot)};
      const { captureAfter, fakeSimulationExec, RESOURCE_POLICY, REPO_ROOT } = await import("./scripts/simulation/verify-simulation-test-support.mjs");
      let observedAbort = false;
      await assert.rejects(captureAfter({
        outputDir: path.join(process.env.TMPDIR, "failed"),
        exec: fakeSimulationExec(),
        repoRoot: REPO_ROOT,
        resourcePolicy: RESOURCE_POLICY,
        primaryNaturalDays: 1,
        crossYearNaturalDays: 1,
        batchSize: 1,
        prepareTimeoutMs: 25,
        prepareFixture: ({ deadline }) => new Promise((_, reject) => {
          deadline.signal.addEventListener("abort", () => {
            observedAbort = true;
            reject(new Error("fixture preparation observed abort"));
          }, { once: true });
        }),
      }), /25ms deadline/);
      assert.equal(observedAbort, true);
      const report = await captureAfter({
        outputDir: path.join(process.env.TMPDIR, "recovered"),
        exec: fakeSimulationExec(),
        repoRoot: REPO_ROOT,
        resourcePolicy: RESOURCE_POLICY,
        primaryNaturalDays: 1,
        crossYearNaturalDays: 1,
        batchSize: 17,
      });
      assert.equal(report.primary.complete, true);
      assert.equal(report.cross_year_four_industry.complete, true);
      assert.equal(report.primary.finalized, true);
      assert.equal(report.cross_year_four_industry.finalized, true);
    `;
    await execFileAsync(process.execPath, ["--input-type=module", "-e", script], { cwd: REPO_ROOT, timeout: 9_000 });
  } finally {
    await rm(tempRoot, { force: true, recursive: true });
  }
});
