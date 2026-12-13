// @vitest-environment jsdom
import { fireEvent, render, within, cleanup } from "@testing-library/react";
import { installHostBaseline } from "../../store/host-baseline.ts";
import { defaultCatalogFixture } from "../../host/catalog-test-fixture.ts";
import { parseProtocolSnapshot } from "../../host/protocol/parse.ts";
import { snapshot } from "../../host/protocol-test-fixtures.ts";
import assert from "node:assert/strict";
import * as views from "./CompanyPanel.tsx";
import { afterEach, test } from "vitest";
import * as React from "react";
import { companyReducer, recordCompanyPage, recordCompanyQueryFailure, startCompanyQuery, updateCompanyReading } from "../../store/company-slice.ts";
import { publicReportGold } from "./public-report-fixture.ts";
import { companyIdOf } from "../../config/company-ids.ts";

function fixture() {
  const query = { generation: 1, companyId: "C-600101", cursor: null };
  const reports = [publicReportGold(), { ...publicReportGold(), id: "8", version_sequence: "3" }];
  const baseline = companyReducer(undefined, installHostBaseline({ generation: "1", companyGeneration: 1,
    snapshot: parseProtocolSnapshot(snapshot(0, 0), "fixture", defaultCatalogFixture),
    companyCatalog: defaultCatalogFixture.companyCatalog, stockCatalog: defaultCatalogFixture.stockCatalog,
    civilDate: "2030-04-02", revision: "1" }));
  const ready = companyReducer(baseline, recordCompanyPage({ ...query, reports, nextCursor: null }));
  return { query, reports, ready };
}

function selectionView(initialState: ReturnType<typeof fixture>["ready"]) {
  type Props = Parameters<typeof views.CompanyPanel>[0];
  let currentState = initialState;
  let currentCompanyId = "C-600101";
  function propsFor(companyId: string): Props {
    const generation = currentState.generation;
    return { companyId, companyState: currentState, initialCivilDate: "2030-04-02", onCompanyChange: () => undefined, onQuery: () => undefined, onAdvanceCivilDay: async () => undefined, onReadingChange: (changes) => {
      currentState = companyReducer(currentState, updateCompanyReading({ generation, companyId, changes }));
    } };
  }
  const element = () => React.createElement(views.CompanyPanel, propsFor(currentCompanyId));
  const view = render(element());
  function selected(expectedVersion: number, companyId = currentCompanyId) {
    currentCompanyId = companyId;
    view.rerender(element());
    const list = within(view.getByRole("list", { name: "公开报告列表" }));
    const pressed = list.getByRole("button", { pressed: true });
    assert.ok(pressed.textContent.includes(`版本 ${expectedVersion}`));
    return currentState.readingByCompany[companyId]?.selectedReportId;
  }
  const buttons = within(view.getByRole("list", { name: "公开报告列表" })).getAllByRole("button");
  fireEvent.click(buttons[1]);
  assert.equal(selected(3), "8");
  assert.equal(buttons[1].getAttribute("aria-pressed"), "true");
  return {
    apply(action: Parameters<typeof companyReducer>[1]) {
      currentState = companyReducer(currentState, action);
      view.rerender(element());
    },
    selected, unmount: view.unmount,
  };
}

afterEach(cleanup);

test("公开报告刷新经过 loading 或 error 后保留仍可见的用户选择", () => {
  const { query, reports, ready } = fixture();
  for (const transition of [
    startCompanyQuery(query),
    recordCompanyQueryFailure({ ...query, message: "报告刷新失败" }),
  ]) {
    const view = selectionView(ready);
    view.apply(transition);
    view.apply(recordCompanyPage({ ...query, reports, nextCursor: null }));
    assert.equal(view.selected(3), "8");
    view.unmount();
  }
});

test("公开报告真正 empty 后清除选择，重新出现报告时使用当前默认报告", () => {
  const { query, reports, ready } = fixture();
  const view = selectionView(ready);
  view.apply(recordCompanyPage({ ...query, reports: [], nextCursor: null }));
  view.apply(recordCompanyPage({ ...query, reports, nextCursor: null }));
  assert.equal(view.selected(2), "7");
});

test("切换公司时旧选择失效后使用新公司的可见报告", () => {
  const { ready } = fixture();
  const view = selectionView(ready);
  const nextCompanyId = companyIdOf("C-002156");
  const nextReport = { ...publicReportGold(), company_id: nextCompanyId, id: "9" };
  nextReport.financials.scope = { Standalone: { entity_id: nextCompanyId } };
  view.apply(recordCompanyPage({ generation: 1, companyId: "C-002156", cursor: null, reports: [nextReport], nextCursor: null }));
  assert.equal(view.selected(2, "C-002156"), "9");
  assert.equal(view.selected(3, "C-600101"), "8");
});
