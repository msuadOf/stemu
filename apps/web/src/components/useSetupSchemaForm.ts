import { useCallback, useEffect, useState } from "react";
import type { SessionSetup } from "../types/engine.ts";
import type { SetupFieldValue } from "../types/generated/SetupFieldValue.ts";
import type { SetupSchema } from "../types/generated/SetupSchema.ts";
import { SetupResolveError, type SetupSchemaClient } from "../host/setup-schema-client.ts";
import { defaultValuesFromSchema } from "./setup-schema-eval.ts";

export interface UseSetupSchemaFormResult {
  readonly schema: SetupSchema | null;
  readonly values: Readonly<Record<string, SetupFieldValue>>;
  readonly fieldErrors: Readonly<Record<string, string>>;
  readonly loading: boolean;
  readonly loadError: string | null;
  readonly setFieldValue: (fieldId: string, value: SetupFieldValue) => void;
  readonly applyPreset: (patch: Readonly<Record<string, SetupFieldValue | undefined>>) => void;
  readonly reload: () => void;
  readonly resolve: (baseSetup: SessionSetup, submittedValues?: Readonly<Record<string, SetupFieldValue>>) => Promise<SessionSetup>;
}

/**
 * 通用初始化设置表单状态钩子：
 * 1. 从传入的后端 SetupSchemaClient 拉取选项定义并初始化默认值；
 * 2. 维护字段值映射与后端返回的字段级报错；
 * 3. 提交时把当前字段值交回后端 resolveSetup，失败时回填字段报错并抛出错误。
 */
export function useSetupSchemaForm(
  client: SetupSchemaClient | null,
): UseSetupSchemaFormResult {
  const [schema, setSchema] = useState<SetupSchema | null>(null);
  const [values, setValues] = useState<Record<string, SetupFieldValue>>({});
  const [fieldErrors, setFieldErrors] = useState<Record<string, string>>({});
  const [loading, setLoading] = useState<boolean>(client !== null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [reloadNonce, setReloadNonce] = useState(0);

  useEffect(() => {
    if (client === null) {
      setSchema(null);
      setValues({});
      setFieldErrors({});
      setLoading(false);
      setLoadError(null);
      return;
    }
    let active = true;
    setLoading(true);
    setLoadError(null);
    setFieldErrors({});
    void client.fetchSchema().then(
      (fetched) => {
        if (!active) return;
        setSchema(fetched);
        setValues(defaultValuesFromSchema(fetched));
        setLoading(false);
      },
      (failure: unknown) => {
        if (!active) return;
        setSchema(null);
        setLoading(false);
        setLoadError(failure instanceof Error ? failure.message : String(failure));
      },
    );
    return () => {
      active = false;
    };
  }, [client, reloadNonce]);

  const setFieldValue = useCallback((fieldId: string, value: SetupFieldValue) => {
    setValues((prev) => ({ ...prev, [fieldId]: value }));
    setFieldErrors((prev) => {
      if (!(fieldId in prev)) return prev;
      const next = { ...prev };
      delete next[fieldId];
      return next;
    });
  }, []);

  const applyPreset = useCallback(
    (patch: Readonly<Record<string, SetupFieldValue | undefined>>) => {
      setValues((prev) => {
        const next = { ...prev };
        for (const [k, v] of Object.entries(patch)) {
          if (v !== undefined) next[k] = v;
        }
        return next;
      });
      setFieldErrors((prev) => {
        const next = { ...prev };
        for (const k of Object.keys(patch)) {
          delete next[k];
        }
        return next;
      });
    },
    [],
  );

  const reload = useCallback(() => {
    client?.reset?.();
    setReloadNonce((n) => n + 1);
  }, [client]);

  const resolve = useCallback(
    async (baseSetup: SessionSetup, submittedValues: Readonly<Record<string, SetupFieldValue>> = values): Promise<SessionSetup> => {
      if (client === null || schema === null) {
        throw new Error(loadError ?? "初始化选项尚未从后端加载完成，请稍候或重试");
      }
      setFieldErrors({});
      try {
        return await client.resolveSetup(baseSetup, submittedValues);
      } catch (failure) {
        if (failure instanceof SetupResolveError) {
          setFieldErrors({ ...failure.fieldErrors });
        }
        throw failure;
      }
    },
    [client, schema, loadError, values],
  );

  return {
    schema,
    values,
    fieldErrors,
    loading,
    loadError,
    setFieldValue,
    applyPreset,
    reload,
    resolve,
  };
}
