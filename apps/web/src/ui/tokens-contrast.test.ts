import assert from "node:assert/strict";
import { readFile, readdir } from "node:fs/promises";
import { test } from "vitest";

const SRC = new URL("../", import.meta.url);

function hex(value: string): [number, number, number] {
  const match = /^#([0-9a-f]{6})$/i.exec(value.trim());
  if (match === null) throw new Error(`token 必须是 6 位十六进制颜色：${value}`);
  const n = Number.parseInt(match[1]!, 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
}
function luminance(color: string): number {
  const [r, g, b] = hex(color).map(channel => { const v = channel / 255; return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; });
  return 0.2126 * r! + 0.7152 * g! + 0.0722 * b!;
}
function contrast(a: string, b: string): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi! + 0.05) / (lo! + 0.05);
}
function block(css: string, selector: string): Record<string, string> {
  const start = css.indexOf(`${selector} {`);
  if (start < 0) throw new Error(`tokens.css 缺少 ${selector} 块`);
  const body = css.slice(start, css.indexOf("}", start));
  return Object.fromEntries([...body.matchAll(/(--[\w-]+):\s*([^;]+);/g)].map(match => [match[1]!, match[2]!.trim()]));
}
async function tokens() {
  const css = await readFile(new URL("ui/tokens.css", SRC), "utf8");
  const light = block(css, ":root");
  return { light, dark: { ...light, ...block(css, '[data-theme="dark"]') } };
}
function designColor(design: string, name: string): string {
  const match = new RegExp(`^\\s+${name}: "(#[0-9A-Fa-f]{6})"`, "m").exec(design);
  if (match === null) throw new Error(`DESIGN.md 缺少颜色 ${name}`);
  return match[1]!.toLowerCase();
}

test("亮色行情图形色、文字色与白字价签底色取 DESIGN.md 规范值", { timeout: 10000 }, async () => {
  const { light } = await tokens();
  const design = await readFile(new URL("../../../DESIGN.md", SRC), "utf8");
  assert.equal(light["--color-rise"], designColor(design, "riseGraphic"));
  assert.equal(light["--color-fall"], designColor(design, "fallGraphic"));
  assert.equal(light["--color-rise-text"], designColor(design, "riseText"));
  assert.equal(light["--color-fall-text"], designColor(design, "fallText"));
  assert.equal(light["--color-rise-label"], designColor(design, "riseLabelSurface"));
  assert.equal(light["--color-fall-label"], designColor(design, "fallLabelSurface"));
  assert.equal(light["--color-brand"], designColor(design, "primary"));
});

test("亮暗主题的行情文字与白字价签满足 WCAG AA，图形色满足非文字 3:1", { timeout: 10000 }, async () => {
  const { light, dark } = await tokens();
  for (const [theme, set] of [["亮色", light], ["暗色", dark]] as const) {
    for (const name of ["--color-rise-text", "--color-fall-text", "--color-text", "--color-text-secondary", "--color-text-muted"]) {
      assert.ok(contrast(set[name]!, set["--color-surface"]!) >= 4.5, `${theme} ${name} 在 surface 上对比度不足`);
    }
    for (const name of ["--color-rise-label", "--color-fall-label", "--color-brand"]) {
      assert.ok(contrast("#ffffff", set[name]!) >= 4.5, `${theme} 白字在 ${name} 上对比度不足`);
    }
    for (const name of ["--color-rise", "--color-fall"]) {
      assert.ok(contrast(set[name]!, set["--color-surface"]!) >= 3, `${theme} 图形色 ${name} 在 surface 上低于 3:1`);
    }
  }
});

async function cssFiles(dir: URL): Promise<URL[]> {
  const out: URL[] = [];
  for (const entry of await readdir(dir, { withFileTypes: true })) {
    const url = new URL(entry.name + (entry.isDirectory() ? "/" : ""), dir);
    if (entry.isDirectory()) out.push(...await cssFiles(url));
    else if (entry.name.endsWith(".css")) out.push(url);
  }
  return out;
}

test("行情图形色不作文字色，白字不叠在图形色底上", { timeout: 10000 }, async () => {
  const graphic = /var\(--(?:up|down|color-rise|color-fall)\)/;
  const violations: string[] = [];
  for (const file of await cssFiles(SRC)) {
    const css = await readFile(file, "utf8");
    for (const match of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
      const [, selector, body] = match;
      const declarations = body!.split(";").map(item => item.trim());
      const name = `${file.pathname.split("/src/")[1]} ${selector!.trim()}`;
      if (declarations.some(item => /^color:/.test(item) && graphic.test(item))) violations.push(`${name}：color 使用图形色`);
      if (declarations.some(item => /^background(?:-color)?:/.test(item) && graphic.test(item)) && declarations.some(item => /^color:\s*(?:#fff\b|#ffffff\b|white\b)/i.test(item))) violations.push(`${name}：白字叠在图形色底上`);
    }
  }
  assert.deepEqual(violations, []);
});
