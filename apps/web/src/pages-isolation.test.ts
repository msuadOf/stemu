import assert from "node:assert/strict";
import { test } from "vitest";
import { ensurePagesIsolation } from "./pages-isolation.ts";

function mockContext(href: string) {
  const registrations: Array<[string, RegistrationOptions | undefined]> = [];
  const navigations: string[] = [];
  const listeners = new Set<() => void>();
  const mockSw = {
    controller: null as ServiceWorker | null,
    addEventListener: (_type: string, listener: () => void) => listeners.add(listener),
    removeEventListener: (_type: string, listener: () => void) => listeners.delete(listener),
    register: async (url: string, options?: RegistrationOptions) => {
      registrations.push([url, options]);
      mockSw.controller = {} as ServiceWorker;
      for (const listener of listeners) listener();
      return {} as ServiceWorkerRegistration;
    },
  };
  const serviceWorker = mockSw as unknown as ServiceWorkerContainer;
  return {
    isolated: false,
    secure: true,
    href,
    serviceWorker,
    replace: (url: string) => { navigations.push(url); },
    cleanUrl: (url: string) => { navigations.push(url); },
    registrations,
    navigations,
  };
}

test("ensurePagesIsolation 接受便携相对路径 ./ 并按当前部署域名与子路径动态注册", async () => {
  const subpath = mockContext("https://gh.02f.cc/stemu/?user=1#chart");
  assert.equal(await ensurePagesIsolation("./", subpath), false);
  assert.deepEqual(subpath.registrations, [
    ["https://gh.02f.cc/stemu/pages-isolation.js", { scope: "/stemu/", updateViaCache: "none" }],
  ]);

  const root = mockContext("https://any-custom-host.example/index.html");
  assert.equal(await ensurePagesIsolation("./", root), false);
  assert.deepEqual(root.registrations, [
    ["https://any-custom-host.example/pages-isolation.js", { scope: "/", updateViaCache: "none" }],
  ]);

  for (const invalid of ["//evil/", "/../", "/./", "/game/\n"]) {
    await assert.rejects(ensurePagesIsolation(invalid, mockContext("https://gh.02f.cc/stemu/")), /路径/);
  }
});
