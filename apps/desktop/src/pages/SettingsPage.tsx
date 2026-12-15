import { type FormEvent, type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import styled, { keyframes } from "styled-components";

import type { ServerSettings } from "../api/bamboo";
import { Glyph, Item, type ItemName } from "../art/Pix";
import {
  Button,
  Panel,
  Rule,
  SearchBox,
  Segmented,
  Select,
  Slider,
  Switch,
  TextArea,
  TextInput,
} from "../components/ui";
import { copyText } from "../lib/format";
import {
  describeDefault,
  FIELDS,
  fieldError,
  type GroupId,
  GROUPS,
  SECTIONS,
  type SettingField,
} from "../settings/fields";
import { useServer } from "../state/ServerContext";
import { useSettingsDraft } from "../state/SettingsDraft";
import { toastStore } from "../state/toastStore";
import { enter, focusRing, textShadow } from "../theme/mixins";

// ---------------------------------------------------------------- 布局

const Form = styled.form`
  display: flex;
  flex: 1;
  flex-direction: column;
  gap: 12px;
  min-height: 0;
`;

const Columns = styled.div`
  display: grid;
  flex: 1;
  grid-template-columns: 232px minmax(0, 1fr);
  gap: 12px;
  min-height: 0;
`;

const Catalog = styled(Panel)`
  padding: 12px 10px;
  overflow-y: auto;
  ${enter(0)}
`;

const SearchSlot = styled.div`
  flex: none;
  margin-bottom: 8px;
`;

const SectionName = styled.div`
  display: flex;
  flex: none;
  align-items: baseline;
  justify-content: space-between;
  gap: 8px;
  margin: 4px 4px 2px;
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

const GroupButton = styled.button<{ $on: boolean }>`
  display: flex;
  flex: none;
  align-items: center;
  gap: 10px;
  width: 100%;
  height: 38px;
  padding: 0 8px;
  border: 2px solid ${({ $on }) => ($on ? "#ffffff" : "transparent")};
  background: ${({ $on }) => ($on ? "rgba(255, 255, 255, 0.1)" : "none")};
  color: ${({ theme, $on }) => ($on ? "#ffffff" : theme.color.textDim)};
  text-align: left;
  ${focusRing}

  &:hover {
    background: rgba(255, 255, 255, 0.08);
    color: #ffffff;
  }
`;

const GroupLabel = styled.span`
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
`;

const ErrorBadge = styled.span`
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
  display: inline-block;
  flex: none;
  width: 8px;
  height: 8px;
  background: ${({ theme }) => theme.color.gold};
  box-shadow: 2px 2px 0 0 rgba(0, 0, 0, 0.6);
`;

const Directory = styled.div`
  flex: none;
  margin-top: auto;
  padding: 10px 4px 0;
  color: ${({ theme }) => theme.color.textFaint};
  font-size: ${({ theme }) => theme.font.tiny};
  line-height: 16px;
`;

const DirectoryPath = styled.button`
  display: block;
  width: 100%;
  margin: 2px 0 6px;
  padding: 0;
  border: 0;
  background: none;
  color: ${({ theme }) => theme.color.textDim};
  font-size: ${({ theme }) => theme.font.tiny};
  line-height: 16px;
  text-align: left;
  overflow-wrap: anywhere;

  &:hover {
    color: ${({ theme }) => theme.color.gold};
  }

  &:focus-visible {
    outline: 2px solid ${({ theme }) => theme.color.gold};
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
  padding: 14px 18px 18px;
  overflow-y: auto;
  animation: ${fadeIn} ${({ theme }) => theme.motion.enter}ms ${({ theme }) => theme.motion.ease};

  @media (prefers-reduced-motion: reduce) {
    animation: none;
  }
`;

const GroupHeader = styled.header`
  display: flex;
  align-items: center;
  gap: 12px;
`;

const GroupTitle = styled.h2`
  font-size: ${({ theme }) => theme.font.title};
  line-height: 32px;
  ${textShadow()}
`;

const GroupSection = styled.span`
  margin-left: auto;
  color: ${({ theme }) => theme.color.textFaint};
  white-space: nowrap;
`;

/** 页面和分组的说明文字。 */
const Lead = styled.p`
  margin-top: 6px;
  color: ${({ theme }) => theme.color.textDim};
  line-height: 1.6;
`;

/** 所属分区（官方设置 / Bamboo 优化设置）的说明，比分组说明淡一档。 */
const SectionLead = styled(Lead)`
  color: ${({ theme }) => theme.color.textFaint};
`;

/** 服务器运行中时的提醒。 */
const Notice = styled.p`
  display: flex;
  align-items: center;
  gap: 10px;
  margin-top: 10px;
  padding: 6px 10px;
  border-left: 4px solid ${({ theme }) => theme.color.gold};
  background: rgba(255, 216, 61, 0.1);
  color: ${({ theme }) => theme.color.text};
`;

// ---------------------------------------------------------------- 一项设置

const Row = styled.div<{ $stack: boolean; $disabled: boolean }>`
  display: grid;
  grid-template-columns: ${({ $stack }) => ($stack ? "minmax(0, 1fr)" : "minmax(0, 1fr) 260px")};
  gap: ${({ $stack }) => ($stack ? "8px" : "8px 20px")};
  align-items: start;
  padding: 14px 0;
  border-top: 2px solid ${({ theme }) => theme.color.rule};
  opacity: ${({ $disabled }) => ($disabled ? 0.55 : 1)};

  &:first-of-type {
    border-top: 0;
  }
`;

const Info = styled.div`
  min-width: 0;
`;

const FieldLabel = styled.div`
  display: flex;
  align-items: center;
  gap: 8px;
  line-height: 24px;
  ${textShadow()}
`;

const Revert = styled.button`
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 0 4px;
  border: 0;
  background: none;
  color: ${({ theme }) => theme.color.gold};
  font-size: ${({ theme }) => theme.font.tiny};
  line-height: 16px;
  text-shadow: none;
  ${focusRing}

  &:hover {
    color: #ffffff;
  }
`;

const Hint = styled.p`
  margin-top: 2px;
  color: ${({ theme }) => theme.color.textDim};
  line-height: 1.55;
`;

const Meta = styled.p`
  margin-top: 4px;
  color: ${({ theme }) => theme.color.textFaint};
  font-size: ${({ theme }) => theme.font.tiny};
  line-height: 16px;
  user-select: text;
`;

const ErrorText = styled.p`
  margin-top: 4px;
  color: ${({ theme }) => theme.color.red};
  ${textShadow()}
`;

const Control = styled.div`
  display: flex;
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
  margin: 14px 0 0;
  color: ${({ theme }) => theme.color.gold};
  line-height: 24px;
  ${textShadow()}

  &:first-child {
    margin-top: 0;
  }
`;

const NoResult = styled.p`
  padding: 40px 0;
  color: ${({ theme }) => theme.color.textFaint};
  text-align: center;
`;

// ---------------------------------------------------------------- 保存栏

const SaveBar = styled(Panel)`
  flex: none;
  flex-direction: row;
  align-items: center;
  gap: 10px;
  padding: 10px 12px 12px 16px;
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
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
`;

const GROUP_ICONS: Record<GroupId, ItemName> = {
  basic: "sign",
  world: "sapling",
  network: "signal",
  auth: "shield",
  forwarding: "relay",
  advanced: "fence",
  performance: "bolt",
  logging: "scroll",
};

const SECTION_FILES = { official: "server.properties", bamboo: "bamboo.toml" } as const;

/** 输入框里显示的数字。NaN 表示正在编辑或者填了非数字，显示成空。 */
const numberText = (value: number) => (Number.isNaN(value) ? "" : String(value));

/** 两个值算不算一样。NaN（输入框清空了）和任何值都不一样。 */
const sameValue = (left: unknown, right: unknown) => left === right;

/** 控件放在说明下面占一整行的那些：长文本、多行文本、密钥和三选一。 */
const stacked = (field: SettingField) =>
  field.control === "choice" ||
  field.control === "password" ||
  (field.control === "text" && (field.wide === true || field.multiline === true));

export function SettingsPage() {
  const { settings, defaults, snapshot, updateSettings } = useServer();
  const { draft, editing, setValue, setNumberText, replace, patch, settle } = useSettingsDraft();
  const [group, setGroup] = useState<GroupId>("basic");
  const [search, setSearch] = useState("");
  const [revealSecret, setRevealSecret] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const query = search.trim().toLowerCase();

  useEffect(() => {
    scrollRef.current?.scrollTo({ top: 0 });
  }, [group, query]);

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
    return null;
  }

  const dirtyKeys = new Set(FIELDS.filter((field) => !sameValue(draft[field.key], settings[field.key])).map((field) => field.key));
  const changed = dirtyKeys.size > 0;
  const running = snapshot?.running ?? false;

  const change = <K extends keyof ServerSettings>(key: K, value: ServerSettings[K]) => {
    setValue(key, value);
    setMessage(null);
  };

  const restoreDefaults = () => {
    replace({ ...defaults, serverDirectory: draft.serverDirectory });
    setMessage("已填入默认值，还没有保存");
  };

  const discard = () => {
    replace(settings);
    setMessage(null);
  };

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault();
    if (!changed || errors.size > 0) {
      return;
    }
    try {
      await updateSettings(draft);
      settle();
      setMessage(running ? "已保存，重启服务器后生效" : "已保存");
    } catch (reason) {
      toastStore.push({ kind: "error", title: "保存失败", body: String(reason), icon: "warning" });
    }
  };

  const copyDirectory = async () => {
    if (await copyText(draft.serverDirectory)) {
      toastStore.push({ kind: "success", title: "目录已复制", body: draft.serverDirectory, icon: "folder" });
    }
  };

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
    // 控件在右边时错误写在说明下面；控件独占一行时写在控件下面，紧挨着出错的地方。
    const error = errors.has(field.key) && <ErrorText role="alert">{errors.get(field.key)}</ErrorText>;
    return (
      // 不用 <label> 包整格：点提示文字时浏览器会把焦点送回输入框，点空白处取消不了聚焦。
      // 输入框自己带 aria-label。
      // Not a wrapping <label>: clicking the hints would send focus back to the
      // input, so clicking elsewhere in the cell could never blur it. Inputs carry
      // their own aria-label.
      <Row key={field.key} $stack={stack} $disabled={field.disabled?.(draft) ?? false}>
        <Info>
          <FieldLabel>
            {field.label}
            {dirty && (
              <Revert
                type="button"
                title="这一项改了还没保存，点一下改回保存的值"
                onClick={() => {
                  patch({ [field.key]: settings[field.key] });
                  setMessage(null);
                }}
              >
                <DirtyDot />
                撤销
              </Revert>
            )}
          </FieldLabel>
          <Hint>{field.hint}</Hint>
          <Meta>
            {field.fileKey} · 默认 {describeDefault(field, defaults)}
          </Meta>
          {!stack && error}
        </Info>
        <Control>{control(field)}</Control>
        {stack && error}
      </Row>
    );
  };

  const activeGroup = GROUPS.find(({ id }) => id === group) ?? GROUPS[0];
  const activeSection = SECTIONS.find(({ id }) => id === activeGroup.section) ?? SECTIONS[0];
  const results = query
    ? FIELDS.filter((field) =>
        [field.label, field.hint, field.fileKey, field.key].some((text) => text.toLowerCase().includes(query)),
      )
    : [];
  const firstInvalid = FIELDS.find((field) => errors.has(field.key));

  let tone: "idle" | "dirty" | "error" | "done" = "idle";
  let status = "每一项都是服务端启动时读一次，保存之后要重启服务器才会生效。";
  if (errors.size > 0) {
    tone = "error";
    status = `${errors.size} 项有误，改好才能保存`;
  } else if (message && !changed) {
    tone = "done";
    status = message;
  } else if (changed) {
    tone = "dirty";
    status = message ?? `${dirtyKeys.size} 项修改还没有保存${running ? "；保存后要重启服务器才生效" : ""}`;
  } else if (message) {
    tone = "done";
    status = message;
  }

  return (
    <Form onSubmit={(event) => void handleSubmit(event)}>
      <Columns>
        <Catalog as="nav" aria-label="设置分类">
          <SearchSlot>
            <SearchBox value={search} label="搜索设置" placeholder="搜索设置项" onChange={setSearch} />
          </SearchSlot>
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
                    $on={!query && item.id === group}
                    aria-current={!query && item.id === group ? "true" : undefined}
                    onClick={() => {
                      setGroup(item.id);
                      setSearch("");
                    }}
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
          <Directory>
            服务器目录（点一下复制）
            <DirectoryPath type="button" title="点一下复制服务器目录" onClick={() => void copyDirectory()}>
              {draft.serverDirectory || settings.serverDirectory}
            </DirectoryPath>
            命令行版加 --server-dir 指到这里，读的是同样的两份文件。
          </Directory>
        </Catalog>

        <Sheet>
          <SheetScroll ref={scrollRef} key={query ? "search" : group}>
            {query ? (
              <>
                <GroupHeader>
                  <GroupTitle>搜索「{search.trim()}」</GroupTitle>
                  <GroupSection>{results.length} 项</GroupSection>
                </GroupHeader>
                <Rule />
                {results.length === 0 ? (
                  <NoResult>没有名字、说明或者键名里带这个词的设置项。</NoResult>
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
                  <GroupSection title={activeSection.hint}>
                    {activeSection.title} · {SECTION_FILES[activeSection.id]}
                  </GroupSection>
                </GroupHeader>
                <Lead>{activeGroup.hint}</Lead>
                <SectionLead>{activeSection.hint}</SectionLead>
                {running && (
                  <Notice role="status">
                    <Item name="warning" />
                    服务器正在运行，现在保存的修改要到下次启动时才生效。
                  </Notice>
                )}
                <Rule />
                {FIELDS.filter((field) => field.group === activeGroup.id).map(fieldRow)}
              </>
            )}
          </SheetScroll>
        </Sheet>
      </Columns>

      <SaveBar as="div">
        <SaveStatus $tone={tone} role="status">
          {tone === "dirty" && <DirtyDot />}
          {tone === "done" && <Glyph name="check" />}
          <span>{status}</span>
          {tone === "error" && firstInvalid && (
            <Button
              type="button"
              $size="small"
              onClick={() => {
                setSearch("");
                setGroup(firstInvalid.group);
              }}
            >
              去看看
            </Button>
          )}
        </SaveStatus>
        <Button type="button" disabled={!changed} onClick={discard}>
          <Glyph name="undo" />
          放弃修改
        </Button>
        <Button type="button" onClick={restoreDefaults}>
          恢复默认值
        </Button>
        <Button type="submit" $variant="bamboo" disabled={!changed || errors.size > 0}>
          <Glyph name="save" />
          保存设置
        </Button>
      </SaveBar>

    </Form>
  );
}
