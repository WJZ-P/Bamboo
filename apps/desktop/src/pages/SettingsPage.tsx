import { type FormEvent, type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import styled, { keyframes } from "styled-components";

import { currentSettings, loadSettings, type ServerSettings } from "../api/bamboo";
import { useSettingsRepair } from "../components/settings/RepairSettings";
import { ReviewChanges } from "../components/settings/ReviewChanges";
import { compareSettings, incomingPatch } from "../settings/merge";
import { settingsSearch } from "../settings/settingsSearch";
import { Glyph, Item, type ItemName } from "../art/Pix";
import {
  Button,
  ConfirmDialog,
  Panel,
  Rule,
  SearchBox,
  Segmented,
  Select,
  Slider,
  Switch,
  TextArea,
  TextInput,
  StateMessage,
} from "../components/ui";
import { useRestart } from "../components/server/PowerControls";
import { isPanel } from "../api/panel";
import { copyValue } from "../lib/copy";
import { openServerDirectory } from "../lib/openDirectory";
import {
  describeDefault,
  FIELDS,
  fieldError,
  type GroupId,
  GROUPS,
  LIVE_FIELDS,
  SECTIONS,
  type SettingField,
} from "../settings/fields";
import { useServer } from "../state/ServerContext";
import { useSettingsDraft } from "../state/SettingsDraft";
import { errorText, toastStore } from "../state/toastStore";
import { appear, enter, focusRing, selection, springy, textShadow, truncate } from "../theme/mixins";

// ---------------------------------------------------------------- 布局

const Form = styled.form`
  display: flex;
  flex: 1;
  flex-direction: column;
  gap: var(--gap);
  min-height: 0;
`;

const Columns = styled.div`
  display: grid;
  flex: 1;
  grid-template-columns: clamp(236px, 22%, 292px) minmax(0, 1fr);
  @media (max-width: 720px) {
    grid-template-columns: minmax(0, 1fr);
    grid-template-rows: auto minmax(0, 1fr);
  }
  gap: var(--gap);
  min-height: 0;
`;

const Catalog = styled(Panel)`
  padding: var(--gap);
  overflow-y: auto;
  @media (max-width: 720px) {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(120px, 36%);
    gap: var(--gap);
    & > div:not(:first-child) { display: none; }
  }
  ${enter(0)}
`;

const CompactGroups = styled.select`
  display: none;
  @media (max-width: 720px) {
    display: block;
    min-width: 0;
    width: 100%;
    font: inherit;
    color: ${({ theme }) => theme.color.text};
    background: ${({ theme }) => theme.color.field};
    border: 2px solid ${({ theme }) => theme.color.fieldBorder};
  }
`;

const SearchSlot = styled.div`
  flex: none;
  margin-bottom: 8px;
  @media (max-width: 720px) { margin-bottom: 0; }
`;

const ChangesOnly = styled.button`
  ${focusRing}
  flex: none;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  min-height: 34px;
  padding: 0 10px;
  border: 2px solid ${({ theme }) => theme.color.rule};
  background: none;
  color: ${({ theme }) => theme.color.textDim};
  ${springy}

  &:hover { background: ${({ theme }) => theme.color.hover}; }
  &[aria-pressed="true"] {
    background: rgba(86, 166, 47, 0.2);
    border-color: ${({ theme }) => theme.color.greenDeep};
    color: ${({ theme }) => theme.color.green};
  }
  @media (max-width: 720px) {
    grid-area: 2 / 2;
    padding: 0 6px;
  }
`;

const SectionName = styled.div`
  display: flex;
  flex: none;
  align-items: baseline;
  justify-content: space-between;
  gap: 8px;
  margin: 6px 4px 4px;
  color: ${({ theme }) => theme.color.gold};
  line-height: 22px;
  ${textShadow()}
  white-space: nowrap;
`;

const SectionFile = styled.span`
  min-width: 0;
  overflow: hidden;
  color: ${({ theme }) => theme.color.textFaint};
  text-overflow: ellipsis;
  font-size: ${({ theme }) => theme.font.tiny};
  text-shadow: none;
`;

const GroupButton = styled.button`
  ${selection}
  display: flex;
  flex: none;
  align-items: center;
  gap: var(--gap);
  width: 100%;
  height: 34px;
  padding: 0 10px;
  color: ${({ theme }) => theme.color.textDim};
  text-align: left;
`;

const GroupLabel = styled.span`
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
`;

const ErrorBadge = styled.span`
  ${appear}
  flex: none;
  min-width: 20px;
  height: 20px;
  padding: 0 4px;
  background: ${({ theme }) => theme.color.redstone.face};
  color: #ffffff;
  line-height: 20px;
  text-align: center;
`;

/** 金色小方点：这里有还没保存的修改。 */
const DirtyDot = styled.span`
  ${appear}
  display: inline-block;
  flex: none;
  width: 8px;
  height: 8px;
  background: ${({ theme }) => theme.color.gold};
  box-shadow: 2px 2px 0 0 rgba(0, 0, 0, 0.6);
`;

const DirectoryRow = styled.footer`
  display: flex;
  flex: none;
  align-items: center;
  gap: 4px;
  margin-top: auto;
  padding-top: 8px;
  border-top: 2px solid ${({ theme }) => theme.color.rule};
  @media (max-width: 720px) {
    grid-area: 2 / 1;
    min-width: 0;
    padding-top: 4px;
  }
`;

const Directory = styled.button`
  display: flex;
  flex: 1;
  align-items: center;
  gap: var(--gap);
  min-width: 0;
  padding: 0 4px;
  border: none;
  background: none;
  text-align: left;
  ${focusRing}

  span { min-width: 0; }

  code {
    ${truncate}
    display: block;
    direction: rtl;
    text-align: left;
    font-family: inherit;
    font-size: ${({ theme }) => theme.font.tiny};
    line-height: 18px;
    color: ${({ theme }) => theme.color.textDim};
  }

  &:hover {
    color: ${({ theme }) => theme.color.gold};
  }
  @media (max-width: 720px) {
    /* 这么窄只看得到路径的最后一两个字，不如不写；悬停和读屏都还有全的。 */
    code { display: none; }
    min-height: 40px;
  }
`;

const Sheet = styled(Panel)`
  padding: 0;
  overflow: hidden;
  ${enter(1)}
`;

const fadeIn = keyframes`
  from {
    opacity: 0;
    transform: translate3d(8px, 0, 0);
  }
  to {
    opacity: 1;
    transform: none;
  }
`;

const SheetScroll = styled.div`
  flex: 1;
  min-height: 0;
  padding: var(--gap) var(--inset) var(--inset);
  overflow-y: auto;
  /* 窗口再宽，标签和它的控件也离得不远，一眼对得上。 / Keeps a label close to its control. */
  & > * { max-width: 860px; }
  animation: ${fadeIn} ${({ theme }) => theme.motion.enter}ms ${({ theme }) => theme.motion.ease};

  @media (prefers-reduced-motion: reduce) {
    animation: none;
  }
`;

const GroupHeader = styled.header`
  min-height: var(--header);
  display: flex;
  align-items: center;
  gap: var(--gap);
  > button { margin-left: auto; }
`;

const GroupTitle = styled.h2`
  ${truncate}
  font-size: ${({ theme }) => theme.font.title};
  line-height: 32px;
  ${textShadow()}
`;

const ResultCount = styled.span`
  color: ${({ theme }) => theme.color.textFaint};
  white-space: nowrap;
`;

const Lead = styled.p`
  margin-top: 4px;
  color: ${({ theme }) => theme.color.textDim};
  line-height: var(--row);
`;

// ---------------------------------------------------------------- 一项设置

const Row = styled.div<{ $stack: boolean; $disabled: boolean }>`
  display: grid;
  grid-template-columns: ${({ $stack }) => ($stack ? "minmax(0, 1fr)" : "minmax(0, 1fr) 260px")};
  @media (max-width: 899px) { grid-template-columns: minmax(0, 1fr); }
  gap: ${({ $stack }) => ($stack ? "8px" : "8px 20px")};
  align-items: start;
  padding: 10px 0;
  border-top: 2px solid ${({ theme }) => theme.color.rule};
  opacity: ${({ $disabled }) => ($disabled ? 0.55 : 1)};

  &:last-child {
    padding-bottom: 0;
  }

  &:first-of-type {
    border-top: 0;
    padding-top: 0;
  }
`;

const Info = styled.div`
  min-width: 0;
  container-type: inline-size;
`;

const FieldLabel = styled.div`
  display: flex;
  align-items: center;
  gap: 8px;
  line-height: var(--row);
  ${textShadow()}

  @container (max-width: 360px) {
    flex-wrap: wrap;
    row-gap: 2px;
    & > button:first-of-type { margin-left: auto; }
  }
`;

const Revert = styled.button`
  flex: none;
  ${appear}
  display: inline-grid;
  place-items: center;
  width: 24px;
  height: 24px;
  @media (max-width: 720px) { width: 32px; height: 32px; }
  padding: 0;
  border: 2px solid ${({ theme }) => theme.color.ink};
  background: ${({ theme }) => theme.light ? theme.color.wellSolid : "#34343e"};
  box-shadow: inset 0 2px ${({ theme }) => theme.light ? theme.color.screenLight : "#52525c"},
    inset 0 -2px ${({ theme }) => theme.light ? theme.color.screenShade : "#20202a"};
  color: ${({ theme }) => theme.color.gold};
  ${focusRing}

  &:hover {
    color: ${({ theme }) => theme.light ? theme.color.gold : "#fff"};
    border-color: currentColor;
    background: ${({ theme }) => theme.light ? theme.color.field : "#51515e"};
  }

  &:active {
    padding-top: 2px;
    box-shadow: inset 0 2px ${({ theme }) => theme.light ? theme.color.screenShade : "#20202a"};
  }
`;

const Hint = styled.p`
  margin-top: 2px;
  color: ${({ theme }) => theme.color.textDim};
  line-height: var(--row);
  overflow-wrap: anywhere;
`;

const Meta = styled.span`
  ${truncate}
  flex: 1;
  color: ${({ theme }) => theme.color.textFaint};
  font-size: ${({ theme }) => theme.font.tiny};
  line-height: 16px;
  text-shadow: none;
  user-select: text;
  @container (max-width: 360px) {
    order: 1;
    flex-basis: 100%;
  }
`;

const FieldDefault = styled.button`
  ${focusRing}
  flex: none;
  padding: 0 2px;
  border: 0;
  background: none;
  color: ${({ theme }) => theme.color.green};
  font-size: 14px;
  line-height: 24px;
  text-decoration: underline;
  text-underline-offset: 3px;
  &:hover { background: ${({ theme }) => theme.color.hover}; }
  @media (max-width: 720px) { line-height: 32px; }
`;

const ErrorText = styled.p`
  ${appear}
  margin-top: 2px;
  color: ${({ theme }) => theme.color.red};
  ${textShadow()}
`;

/** 独占一行的控件跟着说明靠左，放在右边那一列的靠右对齐。 */
const Control = styled.div<{ $stack: boolean }>`
  display: flex;
  justify-content: ${({ $stack }) => ($stack ? "flex-start" : "flex-end")};
  align-items: center;
  gap: 8px;
  min-width: 0;
  min-height: 40px;
`;

const Unit = styled.span`
  flex: none;
  color: ${({ theme }) => theme.color.textDim};
  white-space: nowrap;
`;

const SwitchState = styled.span<{ $on: boolean }>`
  color: ${({ theme, $on }) => ($on ? theme.color.green : theme.color.textFaint)};
`;

const ResultTitle = styled.h3`
  margin: 14px 0 6px;
  color: ${({ theme }) => theme.color.gold};
  line-height: 24px;
  ${textShadow()}

  &:first-child {
    margin-top: 0;
  }
`;

// ---------------------------------------------------------------- 保存栏

const SaveBar = styled(Panel)`
  flex: none;
  flex-direction: row;
  align-items: center;
  gap: var(--gap);
  padding: var(--gap) var(--inset);
  @media (max-width: 650px) {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    & > div { grid-column: 1 / -1; }
    & > button { gap: 3px; padding-inline: 2px; font-size: 14px; }
  }
  ${enter(2)}
`;

const SaveStatus = styled.div<{ $tone: "idle" | "dirty" | "error" | "done" }>`
  display: flex;
  flex: 1;
  align-items: center;
  gap: 10px;
  min-width: 0;
  color: ${({ theme, $tone }) =>
    $tone === "error"
      ? theme.color.red
      : $tone === "dirty"
        ? theme.color.gold
        : $tone === "done"
          ? theme.color.green
          : theme.color.textDim};

  & > span {
    ${appear}
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    @media (max-width: 650px) { white-space: normal; }
  }
`;

const GROUP_ICONS: Record<GroupId, ItemName> = {
  basic: "sign",
  play: "gem",
  world: "sapling",
  network: "signal",
  auth: "shield",
  forwarding: "relay",
  advanced: "fence",
  performance: "bolt",
  backup: "folder",
  logging: "scroll",
};

const SECTION_FILES = { official: "server.properties", bamboo: "bamboo.toml" } as const;

/** 输入框里显示的数字。NaN 表示正在编辑或者填了非数字，显示成空。 */
const numberText = (value: number) => (Number.isNaN(value) ? "" : String(value));

/** 控件放在说明下面占一整行的那些：长文本、多行文本、密钥和三选一。 */
const stacked = (field: SettingField) =>
  field.control === "choice" ||
  field.control === "password" ||
  (field.control === "text" && (field.wide === true || field.multiline === true));

export function SettingsPage() {
  const { settings, defaults, snapshot, phase, outdated, updateSettings, adoptSettings } = useServer();
  const restart = useRestart();
  const { draft, editing, setValue, setNumberText, replace, patch } = useSettingsDraft();
  const [incoming, setIncoming] = useState<ServerSettings | null>(null);
  const [checking, setChecking] = useState(false);
  const [group, setGroup] = useState<GroupId>("basic");
  const [search, setSearch] = useState("");
  const [changesOnly, setChangesOnly] = useState(false);
  const [editingKey, setEditingKey] = useState<keyof ServerSettings | null>(null);
  const [revealSecret, setRevealSecret] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [locate, setLocate] = useState<string | null>(null);
  const [resetting, setResetting] = useState(false);
  const scrollRef = useRef<HTMLDivElement>(null);
  const formRef = useRef<HTMLFormElement>(null);
  const query = search.trim().toLowerCase();
  const filtering = query !== "" || changesOnly;

  useEffect(() => {
    scrollRef.current?.scrollTo({ top: 0 });
  }, [group, query, changesOnly]);

  // 控制台和游戏里的命令（whitelist on、setidletimeout）也会改配置文件。每次进这一页对一遍，
  // 手上有没保存的修改时不动，保存时会列出冲突。
  const running = snapshot?.running ?? false;
  const known = useRef({ settings, draft, running });
  known.current = { settings, draft, running };
  const { ask: askRepair, dialog: repairDialog } = useSettingsRepair(() => void reload());
  useEffect(() => {
    let left = false;
    currentSettings()
      .then((latest) => {
        const { settings, draft } = known.current;
        if (left || !settings || !draft || compareSettings(settings, settings, draft).changed.length) return;
        if (compareSettings(settings, draft, latest).changed.length) {
          adoptSettings(latest);
          patch(incomingPatch(settings, draft, latest, new Set()));
        }
      })
      .catch((reason) => {
        if (left) return;
        toastStore.push({ kind: "error", title: "读取失败", body: errorText(reason), icon: "warning" });
        if (!known.current.running) void askRepair();
      });
    return () => {
      left = true;
    };
  }, [adoptSettings, patch, askRepair]);

  // Ctrl / ⌘ + S 保存，和「保存设置」是同一条路。
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (!(event.ctrlKey || event.metaKey) || event.altKey || event.shiftKey || event.key.toLowerCase() !== "s") return;
      event.preventDefault();
      if (!event.repeat && !document.querySelector('[role="dialog"]')) formRef.current?.requestSubmit();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  useEffect(() => {
    if (!locate) return;
    const row = scrollRef.current?.querySelector<HTMLElement>(`[data-field="${locate}"]`);
    row?.scrollIntoView({ block: "nearest" });
    row?.querySelector<HTMLElement>('input, textarea, [role="slider"], button[aria-invalid]')?.focus();
    setLocate(null);
  }, [locate]);

  const errors = useMemo(() => {
    const result = new Map<keyof ServerSettings, string>();
    if (draft) {
      for (const field of FIELDS) {
        const error = fieldError(field, draft);
        if (error) {
          result.set(field.key, error);
        }
      }
    }
    return result;
  }, [draft]);

  if (!draft || !defaults || !settings) {
    return <StateMessage icon="clock" title="正在读取设置" />;
  }

  const { dirtyKeys, results } = settingsSearch(FIELDS, settings, draft, query, changesOnly, editingKey);
  const chooseGroup = (id: GroupId) => {
    setGroup(id);
    setMessage(null);
    setSearch("");
    setChangesOnly(false);
    setEditingKey(null);
  };
  const changed = dirtyKeys.size > 0;

  const change = <K extends keyof ServerSettings>(key: K, value: ServerSettings[K]) => {
    setValue(key, value);
    setMessage(null);
  };

  const custom = FIELDS.filter((field) => draft[field.key] !== defaults[field.key]);
  const restoreDefaults = () => {
    setResetting(false);
    replace({ ...defaults, serverDirectory: draft.serverDirectory });
    setMessage("已填入默认值");
  };

  const discard = () => {
    replace(settings);
    setMessage("已放弃修改");
  };

  const reload = async () => {
    setChecking(true);
    try {
      const latest = await loadSettings();
      if (!compareSettings(settings, draft, latest).changed.length) {
        // 有草稿时状态栏写着「几项未保存」，这句话得另外弹出来。
        if (changed) toastStore.push({ kind: "success", title: "服务器上没有别的改动", body: "你的草稿还在。", icon: "gear" });
        else setMessage("已经是最新的设置");
      } else if (changed) {
        setIncoming(latest);
      } else {
        adoptSettings(latest);
        replace(latest);
        setMessage("已读取最新设置");
      }
    } catch (reason) {
      toastStore.push({ kind: "error", title: "读取失败", body: errorText(reason), icon: "warning" });
      if (!running) await askRepair();
    } finally {
      setChecking(false);
    }
  };
  const reloadButton = <Button type="button" $size="small" onClick={() => void reload()}>重新读取</Button>;

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault();
    if (saving || checking || !changed || errors.size > 0) {
      return;
    }
    setSaving(true);
    try {
      const result = await updateSettings(draft);
      if (!result.saved) {
        setIncoming(result.settings);
        return;
      }
      replace(result.settings);
      const { applied, waiting } = result;
      setMessage(`已保存 · ${
        dirtyKeys.has("logLevel") ? "日志级别需重启应用后生效"
          : !running ? "下次启动服务器时生效"
          : waiting.length === 0 ? applied.length > 0 ? "已经生效" : "只对新建的世界生效"
          : applied.length > 0 ? "一部分已经生效，其余重启服务器后生效" : "重启服务器后生效"}`);
    } catch (reason) {
      toastStore.push({ kind: "error", title: "保存失败", body: errorText(reason), icon: "warning" });
    } finally {
      setSaving(false);
    }
  };

  const copyDirectory = () => copyValue("目录", draft.serverDirectory, { icon: "folder" });

  const control = (field: SettingField): ReactNode => {
    const invalid = errors.has(field.key);
    const disabled = field.disabled?.(draft) ?? false;

    switch (field.control) {
      case "text":
      case "password": {
        // 多行只给文本项用，密码框永远是单行。
        // Only plain text fields can be multiline; password stays single-line.
        if (field.control === "text" && field.multiline === true) {
          return (
            <TextArea
              aria-label={field.label}
              value={draft[field.key]}
              disabled={disabled}
              aria-invalid={invalid}
              spellCheck={false}
              onChange={(event) => change(field.key, event.target.value)}
            />
          );
        }
        return (
          <>
            <TextInput
              type={field.control === "password" && !revealSecret ? "password" : "text"}
              aria-label={field.label}
              value={draft[field.key]}
              title={field.control === "text" ? draft[field.key] : undefined}
              maxLength={field.maxLength}
              disabled={disabled}
              aria-invalid={invalid}
              spellCheck={false}
              onChange={(event) => change(field.key, event.target.value)}
            />
            {field.control === "password" && (
              <Button
                type="button"
                aria-pressed={revealSecret}
                onClick={() => setRevealSecret(!revealSecret)}
              >
                <Glyph name={revealSecret ? "eyeOff" : "eye"} />
                {revealSecret ? "隐藏" : "显示"}
              </Button>
            )}
          </>
        );
      }
      case "number":
        return (
          <>
            <TextInput
              inputMode="numeric"
              aria-label={field.label}
              value={editing[field.key] ?? numberText(draft[field.key])}
              disabled={disabled}
              aria-invalid={invalid}
              onChange={(event) => {
                setNumberText(field.key, event.target.value);
                setMessage(null);
              }}
            />
            {field.unit && <Unit>{field.unit}</Unit>}
          </>
        );
      case "slider": {
        // 手改过设置文件时值可能越界，滑块本身不显示越界位置，错误提示会说明。
        const value = Math.min(field.max, Math.max(field.min, draft[field.key] || field.min));
        return (
          <Slider
            label={field.label}
            min={field.min}
            max={field.max}
            value={value}
            text={`${numberText(draft[field.key])}${field.unit ? ` ${field.unit}` : ""}`}
            onChange={(next) => change(field.key, next)}
          />
        );
      }
      case "choice":
        return (
          <Segmented
            label={field.label}
            value={draft[field.key]}
            options={field.options}
            disabled={disabled}
            onChange={(next) => change(field.key, next)}
          />
        );
      case "select": {
        // 下拉框的选项类型跟着字段走，这里按字段各自的类型交给它。
        // The option type follows the field, so hand it over per field.
        const key = field.key;
        const options = field.options as readonly { value: string; label: string }[];
        return (
          <Select
            label={field.label}
            value={draft[key] as string}
            options={options}
            disabled={disabled}
            invalid={invalid}
            onChange={(next) => change(key, next as ServerSettings[typeof key])}
          />
        );
      }
      case "toggle":
        return (
          <>
            <Switch
              checked={draft[field.key]}
              aria-label={field.label}
              aria-invalid={invalid}
              disabled={disabled}
              onChange={(next) => change(field.key, next)}
            />
            <SwitchState $on={draft[field.key]}>{draft[field.key] ? "已打开" : "已关闭"}</SwitchState>
          </>
        );
    }
  };

  const fieldRow = (field: SettingField) => {
    const dirty = dirtyKeys.has(field.key);
    const stack = stacked(field);
    const canReset = draft[field.key] !== defaults[field.key];
    const defaultLabel = field.control === "password"
      ? (defaults[field.key] ? "已设置" : "留空")
      : describeDefault(field, defaults);
    const meta = `${field.fileKey} · 默认 ${defaultLabel}`;
    const restore = (source: ServerSettings) => {
      patch({ [field.key]: source[field.key] });
      if (field.control === "password") setRevealSecret(false);
      setMessage(null);
      setEditingKey(null);
    };
    // 控件在右边时错误写在说明下面；控件独占一行时写在控件下面，紧挨着出错的地方。
    const error = errors.has(field.key) && <ErrorText role="alert">{errors.get(field.key)}</ErrorText>;
    return (
      // 不用 <label> 包整格：点提示文字时浏览器会把焦点送回输入框，点空白处取消不了聚焦。
      // 输入框自己带 aria-label。
      // Not a wrapping <label>: clicking the hints would send focus back to the
      // input, so clicking elsewhere in the cell could never blur it. Inputs carry
      // their own aria-label.
      <Row data-field={field.key} key={field.key} $stack={stack} $disabled={field.disabled?.(draft) ?? false}
        onFocus={event => {
          if (changesOnly && event.target.matches('input, textarea, [role="slider"]')) setEditingKey(field.key);
        }}
        onBlur={event => {
          if (!event.currentTarget.contains(event.relatedTarget)) setEditingKey(null);
        }}
      >
        <Info>
          <FieldLabel>
            {field.label}
            <Meta title={meta}>{meta}</Meta>
            {canReset && (
              <FieldDefault
                type="button"
                aria-label={`将${field.label}恢复为默认值`}
                title={`将「${field.label}」恢复为默认值：${defaultLabel}（只修改草稿）`}
                onClick={() => restore(defaults)}
              >
                恢复默认
              </FieldDefault>
            )}
            {dirty && (
              <Revert
                type="button"
                aria-label={`撤销对${field.label}的修改`}
                title={`将「${field.label}」恢复到已保存的值`}
                onClick={() => restore(settings)}
              >
                <Glyph name="undo" />
              </Revert>
            )}
          </FieldLabel>
          {!stack && error ? error : <Hint>{field.hint}</Hint>}
        </Info>
        <Control $stack={stack}>{control(field)}</Control>
        {stack && error}
      </Row>
    );
  };

  const activeGroup = GROUPS.find(({ id }) => id === group) ?? GROUPS[0];
  const firstInvalid = FIELDS.find((field) => errors.has(field.key));

  const effect = dirtyKeys.has("logLevel") || (!changed && !filtering && group === "logging")
    ? "日志级别需重启应用后生效"
    : !running ? "下次启动服务器时生效"
    : !changed ? "有的保存后马上生效，有的要重启服务器"
    : [...dirtyKeys].every((key) => LIVE_FIELDS.includes(key)) ? "保存后马上生效"
    : [...dirtyKeys].some((key) => LIVE_FIELDS.includes(key)) ? "保存后一部分马上生效，其余重启服务器后生效"
    : "保存后重启服务器生效";
  let tone: "idle" | "dirty" | "error" | "done" = "idle";
  let status = effect;
  if (saving) {
    status = "正在保存设置…";
  } else if (errors.size > 0) {
    tone = "error";
    status = `${errors.size} 项有误，请修正后保存`;
  } else if (changed) {
    tone = "dirty";
    status = `${dirtyKeys.size} 项未保存 · ${effect}`;
  } else if (message) {
    tone = "done";
    status = message;
  } else if (outdated) {
    status = "保存过的修改要重启服务器才生效";
  }

  return (
    <Form ref={formRef} onSubmit={(event) => void handleSubmit(event)}>
      <Columns inert={saving || checking}>
        <Catalog as="nav" aria-label="设置分类">
          <SearchSlot onKeyDown={event => {
            if (event.key === "Enter" && event.target instanceof HTMLInputElement) event.preventDefault();
          }}>
            <SearchBox value={search} label="搜索设置" placeholder="搜索设置项" onChange={setSearch} />
          </SearchSlot>
          <CompactGroups aria-label="选择设置分类" value={filtering ? "" : group}
            onChange={event => chooseGroup(event.currentTarget.value as GroupId)}>
            {filtering && <option disabled value="">{changesOnly ? "已修改项" : "搜索结果"}</option>}
            {SECTIONS.map(section => (
              <optgroup key={section.id} label={section.title}>
                {GROUPS.filter(item => item.section === section.id).map(item => {
                  const fields = FIELDS.filter(field => field.group === item.id);
                  const bad = fields.some(field => errors.has(field.key));
                  const dirty = fields.some(field => dirtyKeys.has(field.key));
                  return <option key={item.id} value={item.id}>{item.title}{bad ? " !" : dirty ? " *" : ""}</option>;
                })}
              </optgroup>
            ))}
          </CompactGroups>
          <ChangesOnly type="button" aria-pressed={changesOnly} aria-label="只看修改"
            title="只列出与已保存设置不同的项，可继续输入关键词"
            onClick={() => setChangesOnly(!changesOnly)}>
            只看修改 <span>{dirtyKeys.size}</span>
          </ChangesOnly>
          {SECTIONS.map((section) => (
            <div key={section.id}>
              <SectionName title={section.hint}>
                {section.title}
                <SectionFile>{SECTION_FILES[section.id]}</SectionFile>
              </SectionName>
              {GROUPS.filter((item) => item.section === section.id).map((item) => {
                const fields = FIELDS.filter((field) => field.group === item.id);
                const invalid = fields.filter((field) => errors.has(field.key)).length;
                const dirty = fields.some((field) => dirtyKeys.has(field.key));
                return (
                  <GroupButton
                    key={item.id}
                    type="button"
                    aria-current={!filtering && item.id === group ? "true" : undefined}
                    onClick={() => chooseGroup(item.id)}
                  >
                    <Item name={GROUP_ICONS[item.id]} />
                    <GroupLabel>{item.title}</GroupLabel>
                    {dirty && invalid === 0 && <DirtyDot title="有还没保存的修改" />}
                    {invalid > 0 && <ErrorBadge title={`${invalid} 项有误`}>{invalid}</ErrorBadge>}
                  </GroupButton>
                );
              })}
            </div>
          ))}
          <DirectoryRow>
            {isPanel ? (
              <Directory type="button" title={`复制服务器目录 · ${draft.serverDirectory}`} onClick={() => void copyDirectory()}>
                <Glyph name="copy" />
                <span>复制服务器目录<code><bdi dir="ltr">{draft.serverDirectory}</bdi></code></span>
              </Directory>
            ) : (
              <>
                <Directory type="button" title={`打开服务器目录 · ${draft.serverDirectory}`} onClick={() => void openServerDirectory()}>
                  <Item name="folder" scale={1} />
                  <span>打开服务器目录<code><bdi dir="ltr">{draft.serverDirectory}</bdi></code></span>
                </Directory>
                <Button type="button" $size="small" $square aria-label="复制服务器目录" title="复制服务器目录" onClick={() => void copyDirectory()}>
                  <Glyph name="copy" />
                </Button>
              </>
            )}
          </DirectoryRow>
        </Catalog>

        <Sheet>
          <SheetScroll ref={scrollRef} key={filtering ? "search" : group}>
            {filtering ? (
              <>
                <GroupHeader>
                  <GroupTitle title={search.trim()}>{query ? `搜索「${search.trim()}」` : "未保存的修改"}</GroupTitle>
                  <ResultCount>{changesOnly ? results.filter(f => dirtyKeys.has(f.key)).length : results.length} 项</ResultCount>
                  {reloadButton}
                </GroupHeader>
                <Rule />
                {results.length === 0 ? (
                  <StateMessage icon="gear" title={changesOnly && !changed ? "没有未保存的修改" : "没有匹配的设置"}
                    hint={changesOnly ? "这里只显示与已保存值不同的设置。" : "可按名称、说明或配置键搜索。"}>
                    {query && (!changesOnly || changed)
                      ? <Button type="button" onClick={() => setSearch("")}>清除搜索</Button>
                      : <Button type="button" onClick={() => chooseGroup(group)}>返回设置</Button>}
                  </StateMessage>
                ) : (
                  GROUPS.filter((item) => results.some((field) => field.group === item.id)).map((item) => (
                    <div key={item.id}>
                      <ResultTitle>{item.title}</ResultTitle>
                      {results.filter((field) => field.group === item.id).map(fieldRow)}
                    </div>
                  ))
                )}
              </>
            ) : (
              <>
                <GroupHeader>
                  <Item name={GROUP_ICONS[activeGroup.id]} />
                  <GroupTitle>{activeGroup.title}</GroupTitle>
                  {reloadButton}
                </GroupHeader>
                {activeGroup.id !== "basic" && <Lead>{activeGroup.hint}</Lead>}
                <Rule />
                {FIELDS.filter((field) => field.group === activeGroup.id).map(fieldRow)}
              </>
            )}
          </SheetScroll>
        </Sheet>
      </Columns>

      <SaveBar as="div" inert={checking}>
        <SaveStatus $tone={tone} role="status">
          {tone === "dirty" && <DirtyDot />}
          {tone === "done" && <Glyph name="check" />}
          <span key={status} title={status}>{status}</span>
          {tone === "error" && firstInvalid && (
            <Button
              type="button"
              $size="small"
              onClick={() => {
                chooseGroup(firstInvalid.group);
                setLocate(firstInvalid.key);
              }}
            >
              定位错误
            </Button>
          )}
          {outdated && phase === "running" && !changed && errors.size === 0 && (
            <Button type="button" $size="small" onClick={restart.request}>
              <Glyph name="restart" />
              重启服务器
            </Button>
          )}
        </SaveStatus>
        <Button type="button" disabled={saving || !changed} onClick={discard}>
          <Glyph name="undo" />
          放弃修改
        </Button>
        <Button type="button" disabled={saving || custom.length === 0} aria-haspopup="dialog"
          title={custom.length === 0 ? "现在全部是默认值" : "把全部设置换成默认值（只修改草稿）"} onClick={() => setResetting(true)}>
          恢复默认值
        </Button>
        <Button type="submit" $variant="bamboo" title="保存设置（Ctrl / ⌘ + S）" disabled={saving || !changed || errors.size > 0}>
          <Glyph name="save" />
          保存设置
        </Button>
      </SaveBar>
      {restart.dialog}
      {repairDialog}
      {resetting && (
        <ConfirmDialog title="全部恢复成默认值？" confirm="恢复默认值" onConfirm={restoreDefaults} onCancel={() => setResetting(false)}>
          <p>这 {custom.length} 项会变回默认值：{custom.map((field) => field.label).join("、")}。</p>
          {draft.levelName !== defaults.levelName && (
            <p>世界名字会从「{draft.levelName}」变回「{defaults.levelName}」，保存后下次启动打开的是另一个世界，原来的世界留着不动。</p>
          )}
          <p>先只改页面上的草稿，点「保存设置」才写进文件。</p>
        </ConfirmDialog>
      )}
      {incoming && (
        <ReviewChanges
          base={settings}
          mine={draft}
          current={incoming}
          cancel={() => setIncoming(null)}
          apply={values => {
            adoptSettings(incoming);
            patch(values);
            setIncoming(null);
            setMessage("已同步服务器设置");
          }}
        />
      )}
    </Form>
  );
}
