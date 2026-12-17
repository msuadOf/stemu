// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, test } from "vitest";
import { StockMetrics } from "./StockMetrics.tsx";

afterEach(cleanup);

function value(label: string) {
  return screen.getByText(label).nextElementSibling?.textContent;
}

test("市值按现价和各自股本计算，成交股数只换算一次，换手分母为流通股本", () => {
  const capital = { total_shares: "100000000", float_shares: 20000000 };
  const view = render(<StockMetrics capital={capital} price="1250" volume={1500000} />);
  expect(value("总市值")).toBe("12.5亿元");
  expect(value("流通市值")).toBe("2.5亿元");
  expect(value("总股本")).toBe("1亿股");
  expect(value("流通股本")).toBe("2000万股");
  expect(value("成交量")).toBe("1.5万手");
  expect(value("换手率")).toBe("7.50%");
  view.rerender(<StockMetrics capital={capital} price="1000" volume={0} />);
  expect(value("流通市值")).toBe("2亿元");
  expect(value("换手率")).toBe("0.00%");
  expect(value("成交量")).toBe("0手");
  view.rerender(<StockMetrics capital={capital} price="1000" volume={100} />);
  expect(value("换手率")).toBe("<0.01%");
  view.rerender(<StockMetrics capital={{ total_shares: "9007199254740993", float_shares: 0 }} price="1250" volume={0} />);
  expect(value("换手率")).toBe("--");
  expect(screen.getByTitle("9007199254740993股")).toBeTruthy();
  expect(value("流通市值")).toBe("0元");
  expect(value("市盈率")).toBe("--");
});

test("市盈率按总市值与最新年度净利润计算，亏损显式标亏损，无财报显示占位", () => {
  const capital = { total_shares: "100000000", float_shares: 20000000 };
  // 总市值 = 10 元 * 1 亿股 = 10 亿元；年净利润 = 5000 万元 -> PE = 20.00
  const view = render(<StockMetrics capital={capital} price="1000" volume={0} annualNetIncomeYuan="50000000.00" />);
  expect(value("市盈率")).toBe("20.00");
  view.rerender(<StockMetrics capital={capital} price="1000" volume={0} annualNetIncomeYuan="-1000000.00" />);
  expect(value("市盈率")).toBe("亏损");
  view.rerender(<StockMetrics capital={capital} price="1000" volume={0} annualNetIncomeYuan={null} />);
  expect(value("市盈率")).toBe("--");
});

test("ETF 顶部信息栏展示参考净值（IOPV）与折溢价率", () => {
  const view = render(
    <StockMetrics
      capital={{ total_shares: "5000000000", float_shares: 2000000000 }}
      price="406"
      volume={100000}
      etfMarket={{ iopv: "400", premium_bp: 150 }}
    />,
  );
  const value = (label: string) =>
    Array.from(view.container.querySelectorAll("dt")).find((item) => item.textContent === label)
      ?.nextElementSibling?.textContent;
  expect(value("参考净值")).toBe("4.00元");
  expect(value("折溢价")).toBe("溢价 +1.50%");

  view.rerender(
    <StockMetrics
      capital={{ total_shares: "5000000000", float_shares: 2000000000 }}
      price="396"
      volume={100000}
      etfMarket={{ iopv: "400", premium_bp: -100, issued_shares: 2500000000 }}
    />,
  );
  expect(value("折溢价")).toBe("折价 -1.00%");
  expect(value("流通份额")).toBe("25亿份");
  expect(value("总份额")).toBe("25亿份");
});
