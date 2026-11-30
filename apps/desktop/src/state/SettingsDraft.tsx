import {
  createContext,
  type ReactNode,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
} from "react";

import type { ServerSettings } from "../api/bamboo";
import { FIELDS } from "../settings/fields";
import { useServer } from "./ServerContext";

type Editing = Partial<Record<keyof ServerSettings, string>>;

interface SettingsDraftValue {
  /** 设置页上正在编辑、还没保存的那一份。放在页面之外，切到别的页再回来不会丢。 */
  draft: ServerSettings | null;
  /** 数字输入框正在编辑的原文，只在当前这一轮编辑里盖住草稿的数值。 */
  editing: Editing;
  /** 草稿里有几项和已保存的设置不一样。 */
  unsaved: number;
  setValue: <K extends keyof ServerSettings>(key: K, value: ServerSettings[K]) => void;
  /** 数字输入框。原文留着，这样 `-` 这种半成品不会被马上吞掉。 */
  setNumberText: (key: keyof ServerSettings, text: string) => void;
  /** 整份换掉（恢复默认值、放弃修改）。 */
  replace: (next: ServerSettings) => void;
  /** 只盖掉其中几项（一键预设），别的未保存修改留着。 */
  patch: (values: Partial<ServerSettings>) => void;
  /** 保存成功后清掉输入框原文。 */
  settle: () => void;
}

const SettingsDraftContext = createContext<SettingsDraftValue | null>(null);

export function SettingsDraftProvider({ children }: { children: ReactNode }) {
  const { settings } = useServer();
  const [draft, setDraft] = useState<ServerSettings | null>(settings);
  const [editing, setEditing] = useState<Editing>({});

  useEffect(() => {
    // 设置第一次到达时填草稿；之后 settings 变化（普通保存或一键预设）不覆盖还没保存的编辑。
    // Fill the draft when settings first arrive; later changes never overwrite unsaved edits.
    setDraft((current) => current ?? settings);
  }, [settings]);

  const setValue = useCallback(
    <K extends keyof ServerSettings>(key: K, value: ServerSettings[K]) =>
      setDraft((current) => (current ? { ...current, [key]: value } : current)),
    [],
  );

  const setNumberText = useCallback((key: keyof ServerSettings, text: string) => {
    setEditing((current) => ({ ...current, [key]: text }));
    setDraft((current) =>
      current ? { ...current, [key]: text.trim().length === 0 ? Number.NaN : Number(text) } : current,
    );
  }, []);

  const replace = useCallback((next: ServerSettings) => {
    setDraft(next);
    setEditing({});
  }, []);

  const patch = useCallback((values: Partial<ServerSettings>) => {
    setDraft((current) => (current ? { ...current, ...values } : current));
    setEditing((current) => {
      const next = { ...current };
      for (const key of Object.keys(values) as (keyof ServerSettings)[]) {
        delete next[key];
      }
      return next;
    });
  }, []);

  const settle = useCallback(() => setEditing({}), []);

  const unsaved = useMemo(
    () => (draft && settings ? FIELDS.filter((field) => draft[field.key] !== settings[field.key]).length : 0),
    [draft, settings],
  );

  const value = useMemo(
    () => ({ draft, editing, unsaved, setValue, setNumberText, replace, patch, settle }),
    [draft, editing, unsaved, setValue, setNumberText, replace, patch, settle],
  );
  return <SettingsDraftContext.Provider value={value}>{children}</SettingsDraftContext.Provider>;
}

export function useSettingsDraft() {
  const value = useContext(SettingsDraftContext);
  if (!value) {
    throw new Error("useSettingsDraft 必须在 SettingsDraftProvider 内部使用");
  }
  return value;
}
