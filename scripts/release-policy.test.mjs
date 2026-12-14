import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";

const workflows = new URL("../.github/workflows/", import.meta.url);
const workflow = (name) => readFileSync(new URL(name, workflows), "utf8");

const releaseCapabilityPattern = /softprops\/action-gh-release|ncipollo\/release-action|actions\/create-release|actions\/deploy-pages|peaceiris\/actions-gh-pages|JamesIves\/github-pages-deploy-action|\bgh\s+release\b|\brelease\s+create\b|scripts\/publish-release\.mjs/i;
const performanceForbiddenCommandPattern = /run-full-regression|smoke-(?:pages|deployment)|cargo (?:test|clippy)|pnpm[^\n]*(?: test(?::|\b)| lint\b)/;

export function assertPerformancePolicy(text) {
  const onBlock = text.match(/^on:\n((?:^  [^\n]*\n|^\n)*)/m)?.[1];
  assert.equal(onBlock, "  workflow_dispatch:\n\n", "性能 workflow 只能由 workflow_dispatch 触发");
  const permissionsBlock = text.match(/^permissions:\n((?:^[ \t]+[^\n]*\n|^\n)*)/m)?.[1];
  assert.equal(permissionsBlock, "  contents: read\n\n", "性能 workflow 只能授予 contents: read");
  assert.equal((text.match(/^[ \t]*permissions:/gm) ?? []).length, 1, "性能 workflow 不得覆盖或追加 permissions");
  assert.doesNotMatch(text, /workflows\/ci\.yml/, "性能 workflow 不得调用 CI workflow");
  assert.doesNotMatch(text, /\b(?:contents|pages|id-token|actions):\s*write\b|^[ \t]*permissions:\s*write-all\s*$/m, "性能 workflow 不得包含写权限");
  assert.doesNotMatch(text, releaseCapabilityPattern, "性能 workflow 不得包含发布能力");
  assert.doesNotMatch(text, performanceForbiddenCommandPattern, "性能 workflow 不得执行禁用的回归、测试、lint 或 smoke 命令");
  assert.match(text, /pnpm install --frozen-lockfile/, "性能 workflow 必须保留锁定依赖安装");
  assert.match(text, /playwright install/, "性能 workflow 必须保留 Playwright 安装");
  assert.match(text, /node --test --test-timeout=10000/, "性能 workflow 必须保留短 Node 测试");
}

test("main 的 push 直接触发 Web，发布标签由 Release 入口处理，PR 和其他分支不自动部署", () => {
  for (const filename of readdirSync(workflows).filter((name) => name.endsWith(".yml"))) {
    const text = workflow(filename);
    assert.doesNotMatch(text, /^  (?:pull_request|pull_request_target|schedule|workflow_run):/m, filename);
    if (filename === "release.yml") {
      assert.match(text, /push:\s+tags: \["v\*", "test-\*"\]/);
      assert.doesNotMatch(text, /branches:/);
    } else if (filename === "build-web.yml") {
      const push = text.match(/^  push:\n((?:    [^\n]*\n)+)/m)?.[1];
      assert.equal(push?.trim(), "branches: [main]", "所有 main 更新都要触发，包括纯文档改动");
      assert.match(text, /^  workflow_dispatch:/m);
      assert.match(text, /^  workflow_call:/m);
    } else assert.doesNotMatch(text, /^  push:/m, filename);
  }
  assert.match(workflow("distributions.yml"), /workflow_call:/);
  assert.match(workflow("ci.yml"), /workflow_dispatch:/);
  assert.doesNotMatch(workflow("ci.yml"), /workflow_call:/);
});

test("连续推送先排队再构建，避免共享构建互相取消或旧网页覆盖新网页", () => {
  const text = workflow("build-web.yml");
  assert.match(text, /^concurrency:\s+group: web-pages-\$\{\{ github.ref \}\}\s+cancel-in-progress: false\s+queue: max/m);
  assert.match(text, /if: inputs.reuse-site != true/);
  assert.match(text, /needs.build.result == 'success' \|\| inputs.reuse-site == true/);
});

test("seven independent manual entries cover individual products and all products with Pages", () => {
  for (const [name, runner] of [["windows", "windows-2022"], ["linux", "ubuntu-24.04"], ["macos", "macos-15"]]) {
    const text = workflow(`build-${name}.yml`);
    assert.match(text, /workflow_dispatch:/);
    assert.match(text, /uses: \.\/\.github\/workflows\/distributions.yml/);
    assert.match(text, /product: desktop/);
    assert.ok(text.includes(`operating-systems: '["${runner}"]'`));
    assert.doesNotMatch(text, /contents: write|gh release/);
  }
  assert.match(workflow("build-server.yml"), /product: server/);
  assert.match(workflow("build-web.yml"), /product: web/);
  assert.match(workflow("build-web.yml"), /deploy-pages@v4/);
  assert.match(workflow("build-web.yml"), /environment:\s+name: github-pages/);
  assert.match(workflow("build-web.yml"), /group: github-pages-deployment\s+cancel-in-progress: false\s+queue: max/);
  for (const [filename, product] of [["build-server.yml", "server"], ["build-webui-server.yml", "webui-server"], ["build-all.yml", "all"]]) {
    const text = workflow(filename);
    assert.match(text, /workflow_dispatch:/);
    assert.match(text, /uses: \.\/\.github\/workflows\/distributions.yml/);
    assert.ok(text.includes(`product: ${product}\n`));
    assert.doesNotMatch(text, /operating-systems:|contents: write|gh release/);
  }
  const all = workflow("build-all.yml");
  assert.match(all, /pages:\s+needs: build/);
  assert.match(all, /uses: \.\/\.github\/workflows\/build-web.yml/);
  assert.match(all, /reuse-site: true/);
  assert.match(all, /pages: write/);
  assert.match(all, /id-token: write/);
  assert.doesNotMatch(all, /if: always\(\)|continue-on-error/);
});

test("发布从标签校验直接构建十组制品，只公开本轮核验的资产并部署 Pages", () => {
  const text = workflow("release.yml");
  const jobs = [...text.split("jobs:\n")[1].matchAll(/^  ([a-z][a-z-]*):$/gm)].map((match) => match[1]);
  assert.deepEqual(jobs, ["validate", "distributions", "publish", "pages", "prune-caches"]);
  assert.doesNotMatch(text, /workflows\/ci\.yml|\bci\b/);
  assert.match(text, /uses: \.\/\.github\/workflows\/distributions.yml/);
  assert.match(text, /distributions:\s+needs: validate/);
  assert.match(text, /product: all/);
  assert.match(text, /needs: \[validate, distributions\]/);
  assert.match(text, /scripts\/publish-release.mjs/);
  assert.match(text, /contents: write/);
  assert.match(text, /actions\/download-artifact@v4/);
  assert.doesNotMatch(text, /merge-multiple: true|continue-on-error|release create.*\$\{\{/);
  assert.match(text, /uses: \.\/\.github\/workflows\/build-web.yml/);
  assert.match(text, /pages:\s+needs: publish/);
  assert.match(text, /reuse-site: true/);
  assert.match(text, /needs: \[distributions, publish, pages\]/);
  assert.match(text, /RELEASE_SHA: \$\{\{ needs\.validate\.outputs\.sha \}\}/);
  assert.match(text, /cancel-in-progress: false\s+queue: max/);
});

test("构建与发布入口均不执行 CI、测试、lint、Clippy 或浏览器及部署 smoke", () => {
  // CI 是开发诊断入口，LibOS 性能验收是独立的手动验收入口，均不属于构建/发布链路。
  const nonBuildWorkflows = new Set(["ci.yml", "libos-performance.yml"]);
  for (const filename of readdirSync(workflows).filter((name) => name.endsWith(".yml") && !nonBuildWorkflows.has(name))) {
    assert.doesNotMatch(workflow(filename), /workflows\/ci\.yml|--test(?:\b|-)|\.test\.[cm]?[jt]s|run-full-regression|smoke-(?:pages|deployment)|playwright|cargo (?:test|clippy)|pnpm[^\n]*(?: test(?::|\b)| lint\b)/, filename);
  }

  assertPerformancePolicy(workflow("libos-performance.yml"));
});

test("release accepts only numeric versions or nonempty safe test suffixes", async () => {
  const { parseReleaseTag } = await import("./release-policy.mjs");
  assert.deepEqual(parseReleaseTag("v1.2.3"), { tag: "v1.2.3", prerelease: false });
  assert.deepEqual(parseReleaseTag("test-20261002-120000"), { tag: "test-20261002-120000", prerelease: true });
  assert.equal(parseReleaseTag("test-abc1234").prerelease, true);
  for (const tag of ["v1", "v1.2.3.4", "v01.2.3", "v1.2.3-beta", "test-", "test-../x", "test-a b", "test-x\n", "other"]) assert.throws(() => parseReleaseTag(tag), /tag/);
});
