// @vitest-environment jsdom
import { useState } from "react";
import { afterEach, expect, test } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { StartDateInput } from "./StartDateInput.tsx";

afterEach(cleanup);

function DateForm() {
  const [value, setValue] = useState("2030-01-01");
  return <StartDateInput value={value} onChange={setValue} error={null} />;
}

test("越界日期关联错误，更正为有效闰日后清除提示", async () => {
  const user = userEvent.setup();
  render(<DateForm />);
  const field = screen.getByLabelText(/模拟起始日期/);
  await user.clear(field);
  await user.type(field, "1999-12-31");
  expect(field.getAttribute("aria-invalid")).toBe("true");
  expect(field.getAttribute("aria-describedby")).toBe(screen.getByRole("alert").id);
  expect(screen.getByRole("alert").textContent).toContain("2000-01-01");
  await user.clear(field);
  await user.type(field, "2000-02-29");
  expect(field.getAttribute("aria-invalid")).toBe("false");
  expect(field.hasAttribute("aria-describedby")).toBe(false);
  expect(screen.queryByRole("alert")).toBeNull();
});
