import type { SetupCondition } from "../types/generated/SetupCondition.ts";
import type { SetupField } from "../types/generated/SetupField.ts";
import type { SetupFieldValue } from "../types/generated/SetupFieldValue.ts";
import type { SetupSchema } from "../types/generated/SetupSchema.ts";

export type SetupValuesMap = Readonly<Record<string, SetupFieldValue>>;

/** 从后端下发的 Schema 提取全部字段默认值映射。 */
export function defaultValuesFromSchema(schema: SetupSchema): Record<string, SetupFieldValue> {
  const values: Record<string, SetupFieldValue> = {};
  for (const group of schema.groups) {
    for (const field of group.fields) {
      if (field.default_value !== undefined) {
        values[field.id] = cloneFieldValue(field.default_value);
      }
    }
  }
  return values;
}

export function cloneFieldValue(value: SetupFieldValue): SetupFieldValue {
  if (value.type === "string_list") {
    return { type: "string_list", value: [...value.value] };
  }
  return { ...value };
}

export function fieldValuesEqual(a: SetupFieldValue | undefined, b: SetupFieldValue | undefined): boolean {
  if (a === undefined || b === undefined) return a === b;
  if (a.type !== b.type) return false;
  if (a.type === "string_list" && b.type === "string_list") {
    return a.value.length === b.value.length && a.value.every((item, idx) => item === b.value[idx]);
  }
  return a.value === b.value;
}

/** 计算声明式条件表达式（用于 visible_when / disabled_when）。 */
export function evaluateSetupCondition(condition: SetupCondition, values: SetupValuesMap): boolean {
  switch (condition.op) {
    case "equals":
      return fieldValuesEqual(values[condition.field_id], condition.value);
    case "not_equals":
      return !fieldValuesEqual(values[condition.field_id], condition.value);
    case "contains": {
      const current = values[condition.field_id];
      return current?.type === "string_list" && current.value.includes(condition.item);
    }
    case "all":
      return condition.conditions.every((child) => evaluateSetupCondition(child, values));
    case "any":
      return condition.conditions.some((child) => evaluateSetupCondition(child, values));
  }
}

export function isSetupFieldVisible(field: SetupField, values: SetupValuesMap): boolean {
  if (field.visible_when === undefined) return true;
  return evaluateSetupCondition(field.visible_when, values);
}

/** 返回字段当前的禁用原因（静态宿主禁用优先，其次动态条件禁用）；可用时返回 null。 */
export function getSetupFieldDisabledReason(field: SetupField, values: SetupValuesMap): string | null {
  if (field.disabled_reason !== undefined && field.disabled_reason.trim().length > 0) {
    return field.disabled_reason;
  }
  if (field.disabled_when !== undefined && evaluateSetupCondition(field.disabled_when.condition, values)) {
    return field.disabled_when.reason;
  }
  return null;
}

/** 判断分组的某个快捷预设是否与当前表单值完全一致（用于高亮激活态）。 */
export function isPresetActive(
  presetValues: Readonly<Record<string, SetupFieldValue | undefined>>,
  currentValues: SetupValuesMap,
): boolean {
  const entries = Object.entries(presetValues);
  if (entries.length === 0) return false;
  return entries.every(([fieldId, expected]) => expected !== undefined && fieldValuesEqual(currentValues[fieldId], expected));
}
