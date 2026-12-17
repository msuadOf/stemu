import { useId } from "react";
import type { SetupField } from "../types/generated/SetupField.ts";
import type { SetupFieldValue } from "../types/generated/SetupFieldValue.ts";
import type { SetupGroup } from "../types/generated/SetupGroup.ts";
import type { SetupSchema } from "../types/generated/SetupSchema.ts";
import { Segmented, SettingRow, SettingsGroup, ToggleSwitch } from "../ui/primitives.tsx";
import {
  getSetupFieldDisabledReason,
  isPresetActive,
  isSetupFieldVisible,
  type SetupValuesMap,
} from "./setup-schema-eval.ts";
import "./SetupSchemaForm.css";

export interface SetupSchemaFormProps {
  readonly schema: SetupSchema;
  readonly values: SetupValuesMap;
  readonly onChange: (fieldId: string, value: SetupFieldValue) => void;
  readonly onApplyPreset?: (patch: Readonly<Record<string, SetupFieldValue | undefined>>) => void;
  readonly fieldErrors?: Readonly<Record<string, string>>;
}

/**
 * 后端驱动的通用初始化设置渲染器。
 * 不硬编码任何业务字段，完全按后端下发的 SetupSchema 分组、控件类型、条件显隐、
 * 禁用原因与预设进行渲染；后续新增初始化选项只需修改后端，无需改动本组件。
 */
export function SetupSchemaForm({
  schema,
  values,
  onChange,
  onApplyPreset,
  fieldErrors = {},
}: SetupSchemaFormProps) {
  function applyPreset(patch: Readonly<Record<string, SetupFieldValue | undefined>>) {
    if (onApplyPreset !== undefined) {
      onApplyPreset(patch);
      return;
    }
    for (const [fieldId, val] of Object.entries(patch)) {
      if (val !== undefined) onChange(fieldId, val);
    }
  }

  return (
    <section className="setup-schema-form startup-new-game-settings" aria-label={schema.title}>
      <header className="setup-schema-header">
        <h3>{schema.title}</h3>
        {schema.description.trim().length > 0 && (
          <p className="setup-schema-desc">{schema.description}</p>
        )}
      </header>
      {schema.groups.map((group) => (
        <SetupGroupView
          key={group.id}
          group={group}
          values={values}
          fieldErrors={fieldErrors}
          onChange={onChange}
          onApplyPreset={applyPreset}
        />
      ))}
    </section>
  );
}

interface SetupGroupViewProps {
  readonly group: SetupGroup;
  readonly values: SetupValuesMap;
  readonly fieldErrors: Readonly<Record<string, string>>;
  readonly onChange: (fieldId: string, value: SetupFieldValue) => void;
  readonly onApplyPreset: (patch: Readonly<Record<string, SetupFieldValue | undefined>>) => void;
}

function SetupGroupView({
  group,
  values,
  fieldErrors,
  onChange,
  onApplyPreset,
}: SetupGroupViewProps) {
  const presets = group.presets ?? [];
  const visibleFields = group.fields.filter((field) => isSetupFieldVisible(field, values));
  const hasGroupError = visibleFields.some((field) => fieldErrors[field.id] !== undefined);

  const body = (
    <div className="setup-schema-group-body">
      {group.description !== undefined && group.description.trim().length > 0 && (
        <p className="setup-schema-group-desc">{group.description}</p>
      )}
      {presets.length > 0 && (
        <div className="setup-schema-presets" role="group" aria-label={`${group.title}快捷预设`}>
          {presets.map((preset) => (
            <button
              key={preset.id}
              type="button"
              className="setup-schema-preset-btn"
              aria-pressed={isPresetActive(preset.values, values)}
              onClick={() => onApplyPreset(preset.values)}
            >
              {preset.label}
            </button>
          ))}
        </div>
      )}
      {visibleFields.map((field) => (
        <SetupFieldView
          key={field.id}
          field={field}
          value={values[field.id]}
          disabledReason={getSetupFieldDisabledReason(field, values)}
          error={fieldErrors[field.id]}
          onChange={(next) => onChange(field.id, next)}
        />
      ))}
    </div>
  );

  if (group.collapsible) {
    return (
      <details
        className="setup-schema-group-details"
        open={!group.default_collapsed || hasGroupError ? true : undefined}
      >
        <summary>{group.title}</summary>
        {body}
      </details>
    );
  }

  return (
    <SettingsGroup title={group.title} description={group.description}>
      {presets.length > 0 && (
        <div className="setup-schema-presets" role="group" aria-label={`${group.title}快捷预设`}>
          {presets.map((preset) => (
            <button
              key={preset.id}
              type="button"
              className="setup-schema-preset-btn"
              aria-pressed={isPresetActive(preset.values, values)}
              onClick={() => onApplyPreset(preset.values)}
            >
              {preset.label}
            </button>
          ))}
        </div>
      )}
      {visibleFields.map((field) => (
        <SetupFieldView
          key={field.id}
          field={field}
          value={values[field.id]}
          disabledReason={getSetupFieldDisabledReason(field, values)}
          error={fieldErrors[field.id]}
          onChange={(next) => onChange(field.id, next)}
        />
      ))}
    </SettingsGroup>
  );
}

interface SetupFieldViewProps {
  readonly field: SetupField;
  readonly value: SetupFieldValue | undefined;
  readonly disabledReason: string | null;
  readonly error: string | undefined;
  readonly onChange: (value: SetupFieldValue) => void;
}

function SetupFieldView({
  field,
  value,
  disabledReason,
  error,
  onChange,
}: SetupFieldViewProps) {
  const inputId = useId();
  const disabled = disabledReason !== null;
  const widget = field.widget;

  return (
    <div className="setup-schema-field" data-field-id={field.id} data-widget={widget.kind}>
      {renderWidget(field, widget, value, disabled, disabledReason, inputId, error !== undefined, onChange)}
      {disabledReason !== null && widget.kind !== "toggle" && (
        <small className="feature-unsupported-reason">{disabledReason}</small>
      )}
      {error !== undefined && (
        <p className="setup-schema-field-error" role="alert">
          {error}
        </p>
      )}
    </div>
  );
}

function renderWidget(
  field: SetupField,
  widget: SetupField["widget"],
  value: SetupFieldValue | undefined,
  disabled: boolean,
  disabledReason: string | null,
  inputId: string,
  hasError: boolean,
  onChange: (value: SetupFieldValue) => void,
) {
  switch (widget.kind) {
    case "toggle": {
      const checked = value?.type === "bool" ? value.value : false;
      return (
        <ToggleSwitch
          label={field.label}
          checked={checked}
          disabledReason={disabledReason}
          hint={field.hint}
          onChange={(next) => onChange({ type: "bool", value: next })}
        />
      );
    }

    case "segmented": {
      const current = value?.type === "string" ? value.value : (widget.options[0]?.value ?? "");
      return (
        <SettingRow
          label={field.label}
          hint={field.hint}
          control={
            <Segmented
              label={field.label}
              value={current}
              disabled={disabled}
              options={widget.options.map((opt) => ({ value: opt.value, label: opt.label }))}
              onChange={(next) => onChange({ type: "string", value: next })}
            />
          }
        />
      );
    }

    case "radio": {
      const current = value?.type === "string" ? value.value : "";
      return (
        <fieldset className="setup-schema-radio-group" disabled={disabled}>
          <legend>{field.label}</legend>
          {field.hint !== undefined && <small className="setup-schema-option-hint">{field.hint}</small>}
          {widget.options.map((option) => {
            const optDisabled = disabled || option.disabled_reason !== undefined;
            return (
              <label
                key={option.value}
                className="setup-schema-option-item"
                data-disabled={optDisabled ? "true" : undefined}
              >
                <input
                  type="radio"
                  name={`${inputId}-${field.id}`}
                  value={option.value}
                  checked={current === option.value}
                  disabled={optDisabled}
                  onChange={() => onChange({ type: "string", value: option.value })}
                />
                <span className="setup-schema-option-text">
                  <span className="setup-schema-option-label">{option.label}</span>
                  {option.hint !== undefined && (
                    <span className="setup-schema-option-hint">{option.hint}</span>
                  )}
                  {option.disabled_reason !== undefined && (
                    <span className="feature-unsupported-reason">当前宿主不支持：{option.disabled_reason}</span>
                  )}
                </span>
              </label>
            );
          })}
        </fieldset>
      );
    }

    case "select": {
      const current = value?.type === "string" ? value.value : "";
      return (
        <SettingRow
          label={<label htmlFor={inputId}>{field.label}</label>}
          hint={field.hint}
          control={
            <select
              id={inputId}
              className="setup-schema-select"
              value={current}
              disabled={disabled}
              aria-invalid={hasError}
              onChange={(event) => onChange({ type: "string", value: event.currentTarget.value })}
            >
              {widget.options.map((option) => (
                <option
                  key={option.value}
                  value={option.value}
                  disabled={option.disabled_reason !== undefined}
                >
                  {option.label}
                </option>
              ))}
            </select>
          }
        />
      );
    }

    case "multi_select": {
      const selected = value?.type === "string_list" ? value.value : [];
      const toggleItem = (itemValue: string) => {
        const exists = selected.includes(itemValue);
        const next = exists
          ? selected.filter((item) => item !== itemValue)
          : [...selected, itemValue];
        if (!exists && widget.max_selected !== undefined && next.length > widget.max_selected) {
          return;
        }
        onChange({ type: "string_list", value: next });
      };
      return (
        <fieldset className="setup-schema-multi-group" disabled={disabled}>
          <legend>{field.label}</legend>
          {field.hint !== undefined && <small className="setup-schema-option-hint">{field.hint}</small>}
          {widget.options.map((option) => {
            const checked = selected.includes(option.value);
            const reachedMax =
              !checked && widget.max_selected !== undefined && selected.length >= widget.max_selected;
            const optDisabled = disabled || option.disabled_reason !== undefined || reachedMax;
            return (
              <label
                key={option.value}
                className="setup-schema-option-item"
                data-disabled={optDisabled ? "true" : undefined}
              >
                <input
                  type="checkbox"
                  value={option.value}
                  checked={checked}
                  disabled={optDisabled}
                  onChange={() => toggleItem(option.value)}
                />
                <span className="setup-schema-option-text">
                  <span className="setup-schema-option-label">{option.label}</span>
                  {option.hint !== undefined && (
                    <span className="setup-schema-option-hint">{option.hint}</span>
                  )}
                  {option.disabled_reason !== undefined && (
                    <span className="feature-unsupported-reason">当前宿主不支持：{option.disabled_reason}</span>
                  )}
                </span>
              </label>
            );
          })}
        </fieldset>
      );
    }

    case "text": {
      const current = value?.type === "string" ? value.value : "";
      return (
        <SettingRow
          label={<label htmlFor={inputId}>{field.label}</label>}
          hint={field.hint}
          control={
            <input
              id={inputId}
              type="text"
              className="setup-schema-input"
              value={current}
              disabled={disabled}
              placeholder={widget.placeholder}
              maxLength={widget.max_length}
              aria-invalid={hasError}
              onChange={(event) => onChange({ type: "string", value: event.currentTarget.value })}
            />
          }
        />
      );
    }

    case "date": {
      const current = value?.type === "string" ? value.value : "";
      return (
        <SettingRow
          label={<label htmlFor={inputId}>{field.label}</label>}
          hint={field.hint}
          control={
            <input
              id={inputId}
              type="date"
              className="setup-schema-input"
              value={current}
              min={widget.min}
              max={widget.max}
              disabled={disabled}
              aria-invalid={hasError}
              onChange={(event) => onChange({ type: "string", value: event.currentTarget.value })}
            />
          }
        />
      );
    }

    case "number": {
      const current = value?.type === "number" && Number.isFinite(value.value) ? String(value.value) : "";
      return (
        <SettingRow
          label={<label htmlFor={inputId}>{field.label}</label>}
          hint={field.hint}
          control={
            <span className="setup-schema-input-wrap">
              <input
                id={inputId}
                type="number"
                className="setup-schema-input"
                value={current}
                min={widget.min}
                max={widget.max}
                step={widget.step ?? "any"}
                placeholder={widget.placeholder}
                disabled={disabled}
                aria-invalid={hasError}
                onChange={(event) => {
                  const raw = event.currentTarget.value;
                  const parsed = raw.trim() === "" ? Number.NaN : Number(raw);
                  onChange({ type: "number", value: parsed });
                }}
              />
              {widget.unit !== undefined && <span className="setup-schema-unit">{widget.unit}</span>}
            </span>
          }
        />
      );
    }

    case "notice":
      return (
        <p className="setup-schema-notice" data-tone={widget.tone} role="status">
          {widget.text}
        </p>
      );

    case "info_table":
      return (
        <div className="setup-schema-table-wrap">
          <table className="setup-schema-table" aria-label={field.label}>
            <caption>{field.label}</caption>
            <thead>
              <tr>
                {widget.columns.map((col, idx) => (
                  <th key={idx} scope="col">
                    {col}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {widget.rows.map((row, rowIdx) => (
                <tr key={rowIdx}>
                  {row.map((cell, cellIdx) =>
                    cellIdx === 0 ? (
                      <th key={cellIdx} scope="row">
                        {cell}
                      </th>
                    ) : (
                      <td key={cellIdx}>{cell}</td>
                    ),
                  )}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      );
  }
}
