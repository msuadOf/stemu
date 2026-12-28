import assert from "node:assert/strict";
import ts from "typescript";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { test } from "vitest";

test("公共生命周期与存档命令不依赖平台实现", () => {
  for (const file of ["useSessionHostLifecycle.ts", "useSaveCommands.ts"]) {
    const source = readFileSync(new URL(file, import.meta.url), "utf8");
    assert.doesNotMatch(
      source,
      /WasmDocumentMemory|WasmMemoryAdmission|WasmMemoryStorageError|VITE_ENGINE_HOST|VITE_REMOTE_BASE_URL|["'](?:wasm|tauri)["']/,
      file,
    );
  }
});

function checkRuntimeImports(entry: URL, read: (file: URL) => string, seen = new Set<string>()) {
  if (seen.has(entry.href)) return;
  seen.add(entry.href);
  const file = ts.createSourceFile(entry.pathname, read(entry), ts.ScriptTarget.Latest);
  function visit(node: ts.Node) {
    let specifier: ts.Expression | undefined;
    if (ts.isImportDeclaration(node) && !node.importClause?.isTypeOnly) specifier = node.moduleSpecifier;
    if (ts.isExportDeclaration(node) && !node.isTypeOnly) specifier = node.moduleSpecifier;
    if (ts.isCallExpression(node) && node.expression.kind === ts.SyntaxKind.ImportKeyword)
      specifier = node.arguments[0];
    if (specifier && ts.isStringLiteral(specifier) && specifier.text.startsWith(".")) {
      const target = new URL(specifier.text, entry);
      assert.doesNotMatch(
        target.pathname,
        /\/host\/(?:worker-host|tauri-host|remote-host|wasm-document-memory-owner)(?:\.ts)?$/,
        entry.pathname,
      );
      if (target.pathname.includes("/src/app/")) {
        const resolved = /\.tsx?$/.test(target.pathname)
          ? target
          : [".ts", ".tsx", "/index.ts"]
              .map((suffix) => new URL(target.href + suffix))
              .find((url) => existsSync(url));
        if (resolved) checkRuntimeImports(resolved, read, seen);
      }
    }
    ts.forEachChild(node, visit);
  }
  visit(file);
}

test("应用入口通过中间模块重新导出平台实现也会被拒绝", () => {
  const entry = new URL("entry.ts", import.meta.url);
  assert.throws(
    () =>
      checkRuntimeImports(entry, (file) =>
        file.href === entry.href ? 'import "./bridge.ts"' : 'export * from "../host/tauri-host.ts"',
      ),
    /bridge\.ts/,
  );
  for (const name of ["useSessionHostLifecycle.ts", "useSaveCommands.ts"]) {
    checkRuntimeImports(new URL(name, import.meta.url), (file) => readFileSync(file, "utf8"));
  }
});

test("共享行情模型不从组件、移动视图或应用入口反向导入类型与实现", () => {
  const directory = new URL("../market/", import.meta.url);
  for (const name of readdirSync(directory)) {
    if (!name.endsWith(".ts") || name.endsWith(".test.ts")) continue;
    const file = ts.createSourceFile(name, readFileSync(new URL(name, directory), "utf8"), ts.ScriptTarget.Latest);
    for (const node of file.statements) {
      if (!ts.isImportDeclaration(node) && !ts.isExportDeclaration(node)) continue;
      const specifier = node.moduleSpecifier;
      if (specifier && ts.isStringLiteral(specifier)) {
        assert.doesNotMatch(specifier.text, /^\.\.\/(components|mobile|app)\//, name);
      }
    }
  }
});
