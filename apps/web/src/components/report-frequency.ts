import type { ReportFrequency } from "../types/generated/ReportFrequency";
import type { MonthlyReportDelay } from "../types/generated/MonthlyReportDelay";
import { parseMonthlyReportSchedule } from "../save/schema/monthly-report-schedule.ts";

export type ReportFrequencyDraft = ReportFrequency | "Monthly";

export function reportFrequency(frequency: string) {
  if (frequency !== "Quarterly" && frequency !== "Monthly") throw new Error(`无效财报频率：${frequency}`);
  return frequency;
}

export function monthlyDraft(selected: string, selectedDay: string, selectedTime: string, selectedDelay: string): ReportFrequencyDraft {
  if (!["", "FirstDayEvening", "TenthDayEvening", "Custom"].includes(selected)) throw new Error(`月报排期无效：${selected}，请重新选择排期`);
  if (!/^(?:0|[1-9]\d*)$/.test(selectedDelay) || Number(selectedDelay) > 31) throw new Error("月报随机延迟必须为不延迟或1–31日的整数上限，请重新选择");
  const parsedDelay: MonthlyReportDelay = selectedDelay === "0" ? "None" : { Uniform: { max_days: Number(selectedDelay) } };
  const matches = /^(\d{2}):(\d{2})(?::(\d{2}))?$/.exec(selectedTime);
  if (selected === "Custom") {
    if (selectedDay !== "" && (!/^[1-9]\d?$/.test(selectedDay) || Number(selectedDay) > 28)) throw new Error("月报日期必须为次月1–28日整数，不自动截断；请修改日期");
    if (selectedTime !== "" && (matches === null || Number(matches[1]) > 23 || Number(matches[2]) > 59 || (matches[3] !== undefined && Number(matches[3]) > 59))) throw new Error("月报时间必须为00:00:00–23:59:59，不自动截断；请修改时间");
  }
  if (selected !== "" && !(selected === "Custom" && (selectedDay === "" || selectedTime === ""))) {
    const input = selected === "Custom" ? { Custom: { day: Number(selectedDay), second_of_day: Number(matches![1]) * 3600 + Number(matches![2]) * 60 + (matches![3] === undefined ? 0 : Number(matches![3])), delay: parsedDelay } } : { Preset: { preset: selected, delay: parsedDelay } };
    return { Monthly: { schedule: parseMonthlyReportSchedule(input, "月报设置") } };
  }
  return "Monthly";
}
