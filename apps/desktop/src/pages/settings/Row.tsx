import { type ReactNode, useEffect, useRef, useState } from "react";
import styled, { keyframes } from "styled-components";

import type { ServerSettings } from "../../api";
import { t } from "../../i18n";
import { describe, fieldError, nameOf, type SettingField } from "../../settings/fields";
import { server } from "../../state/server";
import { type SettingKey, settings } from "../../state/settings";
import { Button, Field, IconButton, Input, Lever, media, Notice, NumberInput, Pick, Slide, Tag, TextArea } from "../../ui";
import { MotdColors } from "./Motd";

const glow = keyframes`
  0%, 100% { opacity: 0; }
  15%, 70% { opacity: 1; }
`;

const Box = styled.div`
  position: relative;
  display: grid;
  gap: 10px;
  padding: 14px 0;

  & + & {
    border-top: 2px solid rgb(255 255 255 / 0.1);
  }

  /* 搜到的、点过来的那一项：框亮一下。 / The one just jumped to. */
  &[data-target]::before {
    content: "";
    position: absolute;
    inset: 2px -10px;
    border: 2px solid var(--gold);
    pointer-events: none;
    animation: ${glow} 2400ms steps(12) both;
  }
`;

const Entry = styled(Field)<{ $control: SettingField["control"] }>`
  && {
    grid-template-columns: ${({ $control }) =>
      $control === "toggle" ? "minmax(0, 1fr) auto" : $control === "area" ? "minmax(0, 1fr)" : "minmax(0, 1fr) minmax(0, 340px)"};
    align-items: center;
    gap: 8px 28px;
  }

  ${media.phone} {
    && {
      grid-template-columns: ${({ $control }) => ($control === "toggle" ? "minmax(0, 1fr) auto" : "minmax(0, 1fr)")};
    }
  }
`;

/* 说明底下的一行：什么时候生效、原来是多少。 */
const Meta = styled.span`
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 4px 12px;
  margin-top: 6px;

  &:empty {
    display: none;
  }

  & > [data-edited] {
    color: var(--gold);
  }
`;

const Side = styled.div`
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  justify-self: end;
  max-width: 100%;

  &[data-wide] {
    justify-self: stretch;
    & > :first-child {
      flex: 1;
    }
  }

  ${media.phone} {
    justify-self: start;
    &[data-wide] {
      justify-self: stretch;
    }
  }
`;

type Set = <K extends SettingKey>(key: K, value: ServerSettings[K]) => void;

function Secret({ value, off, onChange }: { value: string; off: boolean; onChange: (value: string) => void }) {
  const [shown, setShown] = useState(false);
  return (
    <Side data-wide="">
      <Input mono type={shown ? "text" : "password"} autoComplete="new-password" spellCheck={false} value={value} disabled={off} onChange={onChange} />
      <IconButton icon={shown ? "eyeOff" : "eye"} label={shown ? t("遮住", "Hide") : t("看一眼", "Show")} disabled={off} onClick={() => setShown(!shown)} />
    </Side>
  );
}

function Control({ field, value, off, set }: { field: SettingField; value: ServerSettings; off: boolean; set: Set }) {
  switch (field.control) {
    case "toggle":
      return <Lever on={value[field.key]} disabled={off} onChange={(on) => set(field.key, on)} />;
    case "number":
      return (
        <Side>
          <NumberInput value={value[field.key]} min={field.min} max={field.max} unit={field.unit && t(field.unit)} disabled={off} onChange={(next) => set(field.key, next)} />
        </Side>
      );
    case "slider":
      return (
        <Slide label={nameOf(field)} value={value[field.key]} min={field.min} max={field.max} format={(next) => describe(field, next)} disabled={off} onChange={(next) => set(field.key, next)}>
          {describe(field, value[field.key])}
        </Slide>
      );
    case "select":
      return (
        <Pick
          value={value[field.key] as string}
          options={field.options.map((option) => ({ value: option.value as string, label: t(option.label), note: option.note && t(option.note) }))}
          disabled={off}
          onChange={(next) => set(field.key, next as never)}
        />
      );
    case "password":
      return <Secret value={value[field.key]} off={off} onChange={(next) => set(field.key, next)} />;
    case "area":
      return <TextArea rows={2} mono={field.mono} maxLength={field.maxLength} value={value[field.key]} disabled={off} onChange={(next) => set(field.key, next)} />;
    case "text":
      return (
        <Input mono={field.mono} maxLength={field.maxLength} spellCheck={false} placeholder={field.placeholder && t(field.placeholder)} value={value[field.key]} disabled={off} onChange={(next) => set(field.key, next)} />
      );
  }
}

/** 别处也改了这一项：两个值摆出来，用谁的自己挑。 / Changed here and elsewhere: show both and let them choose. */
function Clash({ field, mine, theirs }: { field: SettingField; mine: ServerSettings; theirs: ServerSettings }) {
  const own = describe(field, mine[field.key]);
  const other = describe(field, theirs[field.key]);
  return (
    <Notice
      tone="wait"
      icon="warning"
      action={
        <>
          <Button size="small" onClick={() => settings.edit(field.key, mine[field.key])}>{t("用我的", "Keep mine")}</Button>
          <Button size="small" onClick={() => settings.discard(field.key)}>{t("用别处的", "Take theirs")}</Button>
        </>
      }
    >
      {t(`你改的时候，别处也改了这一项。你的：${own}。别处的：${other}。`, `This was also changed elsewhere meanwhile. Yours: ${own}. Theirs: ${other}.`)}
    </Notice>
  );
}

function EffectTag({ field, waiting }: { field: SettingField; waiting: boolean }) {
  const running = server.use((view) => view.snapshot?.state === "running");
  if (waiting) return <Tag tone="wait">{t("存好了，等重启", "Saved, waits for a restart")}</Tag>;
  // 没开着就没有这回事；只对新世界的，那一节的说明里写着。 / Moot while stopped.
  if (!running || field.effect === "new") return null;
  return field.effect === "now"
    ? <Tag tone="good">{t("马上生效", "Takes effect at once")}</Tag>
    : <Tag>{t("重启后生效", "Needs a restart")}</Tag>;
}

/** 设置里的一项。`target` 是从别处跳过来的那一项：滚到它，焦点放上去。 */
export function SettingRow({ field, target, extra }: { field: SettingField; target?: boolean; extra?: ReactNode }) {
  const { saved, defaults, draft, clashes } = settings.use((view) => view);
  const waiting = server.use((view) => view.snapshot?.waiting.includes(field.key) ?? false);
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!target) return;
    box.current?.scrollIntoView({ block: "center" });
    (box.current?.querySelector<HTMLElement>("input, textarea") ?? box.current?.querySelector("button"))?.focus({ preventScroll: true });
  }, [target]);
  if (!saved) return null;
  const value: ServerSettings = { ...saved, ...draft };
  const edited = field.key in draft;
  const unused = field.unused?.(value);
  const error = fieldError(field, value);
  const factory = defaults && defaults[field.key] !== value[field.key] ? defaults[field.key] : undefined;
  const set: Set = (key, next) => settings.edit(key, next);
  const remedy = error ? field.remedy : undefined;
  return (
    <Box ref={box} data-target={target ? "" : undefined} data-setting={field.key}>
      <Entry
        inline
        $control={field.control}
        label={nameOf(field)}
        error={error}
        note={
          <>
            {t(field.hint)}
            {unused && <> {t(unused)}</>}
            <Meta>
              <EffectTag field={field} waiting={waiting && !edited} />
              {(field.control === "number" || field.control === "slider") && field.special && value[field.key] !== field.special.at && (
                <span>{t(`填 ${field.special.at} 是${field.special.means.zh}`, `${field.special.at} means ${field.special.means.en}`)}</span>
              )}
              {edited ? (
                <span data-edited="">
                  {t("改过，存着的是 ", "Edited. Saved: ")}{describe(field, saved[field.key])}{" "}
                  <Button tone="link" onClick={() => settings.discard(field.key)}>{t("撤回", "Undo")}</Button>
                </span>
              ) : factory !== undefined && !unused && (
                <span>
                  {t("缺省是 ", "Default: ")}{describe(field, factory)}{" "}
                  <Button tone="link" onClick={() => settings.edit(field.key, factory as never)}>{t("改回缺省", "Use the default")}</Button>
                </span>
              )}
            </Meta>
          </>
        }
      >
        <Control field={field} value={value} off={Boolean(unused)} set={set} />
      </Entry>
      {field.key === "motd" && <MotdColors box={box} />}
      {remedy && (
        <div>
          <Button size="small" onClick={() => Object.entries(remedy.edits).forEach(([key, next]) => settings.edit(key as SettingKey, next as never))}>
            {t(remedy.label)}
          </Button>
        </div>
      )}
      {clashes.includes(field.key) && <Clash field={field} mine={value} theirs={saved} />}
      {extra}
    </Box>
  );
}
