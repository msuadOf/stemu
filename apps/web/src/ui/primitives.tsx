import { useId, type ReactNode } from "react";
import "./primitives.css";
import { SETTING_SCOPE_LABELS, type SettingScope } from "./setting-scope.ts";

export function ScopeTag({ scope }: { scope: SettingScope }) {
  return <span className="ui-scope-tag" data-scope={scope}>{SETTING_SCOPE_LABELS[scope]}</span>;
}

/** 设置分组卡片：标题、生效范围与说明；内容沿用各业务组件自己的表单语义。 */
export function SettingsGroup({ title, scope, description, children, className }: { title: string; scope?: SettingScope; description?: ReactNode; children: ReactNode; className?: string }) {
  const id = useId();
  return <section className={`ui-settings-group${className === undefined ? "" : ` ${className}`}`} aria-labelledby={`${id}-title`}>
    <header className="ui-settings-group-head">
      <h4 id={`${id}-title`}>{title}</h4>
      {scope !== undefined && <ScopeTag scope={scope} />}
    </header>
    {description !== undefined && <p className="ui-settings-group-description">{description}</p>}
    <div className="ui-settings-group-body">{children}</div>
  </section>;
}

export interface SegmentedOption<T extends string> { readonly value: T; readonly label: string }

/** 少量互斥选项的分段按钮组（按钮 + aria-pressed），用于主题、数据源等本机偏好。 */
export function Segmented<T extends string>({ label, value, options, onChange, disabled = false }: { label: string; value: T; options: readonly SegmentedOption<T>[]; onChange: (value: T) => void; disabled?: boolean }) {
  if (!options.some(option => option.value === value)) throw new Error(`分段选项「${label}」的当前值 ${value} 不在可选范围内`);
  return <div className="ui-segmented" role="group" aria-label={label}>
    {options.map(option => <button key={option.value} type="button" aria-pressed={option.value === value} disabled={disabled} onClick={() => { if (option.value !== value) onChange(option.value); }}>{option.label}</button>)}
  </div>;
}

/** 一行设置：左侧名称与说明，右侧控件。 */
export function SettingRow({ label, hint, control }: { label: ReactNode; hint?: ReactNode; control: ReactNode }) {
  return <div className="ui-setting-row">
    <div className="ui-setting-row-text"><span className="ui-setting-row-label">{label}</span>{hint !== undefined && <small>{hint}</small>}</div>
    <div className="ui-setting-row-control">{control}</div>
  </div>;
}

/**
 * 开关（role=switch）。disabledReason 非空时禁用、变灰并在下方展示原因——
 * 用于宿主声明不支持的功能：选项照常列出，等宿主支持后自动可用。
 */
export function ToggleSwitch({ label, checked, onChange, disabledReason = null, hint }: { label: string; checked: boolean; onChange: (checked: boolean) => void; disabledReason?: string | null; hint?: ReactNode }) {
  const id = useId();
  const disabled = disabledReason !== null;
  return <div className="ui-toggle" data-disabled={disabled ? "true" : undefined}>
    <label className="ui-toggle-row" htmlFor={id}>
      <input id={id} type="checkbox" role="switch" checked={checked} disabled={disabled} aria-describedby={disabled ? `${id}-reason` : undefined} onChange={event => onChange(event.currentTarget.checked)} />
      <span className="ui-toggle-track" aria-hidden="true"><span className="ui-toggle-thumb" /></span>
      <span className="ui-toggle-label">{label}</span>
    </label>
    {hint !== undefined && <small className="ui-toggle-hint">{hint}</small>}
    {disabled && <small id={`${id}-reason`} className="feature-unsupported-reason">当前宿主不支持：{disabledReason}</small>}
  </div>;
}
