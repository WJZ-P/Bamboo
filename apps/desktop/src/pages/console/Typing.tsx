import { type FormEvent, type KeyboardEvent, type Ref, useEffect, useId, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState } from "react";
import styled, { keyframes } from "styled-components";

import { t } from "../../i18n";
import { Button, clickSound, media, onDark, scroll } from "../../ui";
import { history, send } from "./answers";
import type { Option, Reading } from "./grammar";
import { useKnown } from "./known";

const Form = styled.form`
  position: relative;
  display: grid;
  flex: 1;
  grid-template-columns: minmax(0, 1fr) auto;
  gap: 10px;
  align-items: center;
  min-width: 0;
`;

const Field = styled.label`
  position: relative;
  display: block;
  height: 60px;
  overflow: hidden;
  border: 2px solid #000000;
  background: rgb(0 0 0 / 0.7);
  box-shadow: inset 2px 2px 0 rgb(255 255 255 / 0.12);
  ${onDark}
  cursor: text;

  ${media.mouse} {
    &:hover:not([data-off]) { border-color: #a0a4b0; }
  }

  &:focus-within { border-color: #ffffff; }
  &[data-off] { cursor: not-allowed; }

  ${media.phone} { height: 52px; }
`;

/* 输入框里的字是透明的，颜色画在底下这一层；两层的字一模一样，光标才对得上。 */
const Paint = styled.span`
  position: absolute;
  inset: 0 16px;
  overflow: hidden;
  line-height: 56px;
  white-space: pre;
  pointer-events: none;
  font-kerning: none;

  & > span { position: absolute; left: 0; }
  i { font-style: normal; }
  [data-tone="word"] { color: #ffffff; }
  [data-tone="value"] { color: #7fe0e0; }
  [data-tone="bad"] { color: #ff6a5a; text-decoration: underline wavy 2px; text-underline-offset: 6px; }
  [data-tone="ghost"] { color: #8d919d; }

  ${media.phone} { inset-inline: 12px; line-height: 48px; }
`;

const Typed = styled.input`
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  padding: 0 16px;
  color: transparent;
  caret-color: #ffffff;
  text-shadow: none;
  font-kerning: none;
  outline: none;

  &::selection { background: rgb(120 170 255 / 0.45); color: transparent; }
  &:disabled { cursor: not-allowed; }
  ${media.phone} { padding-inline: 12px; }
`;

const unroll = keyframes`
  from { clip-path: inset(100% 0 0 0); }
  to { clip-path: inset(0); }
`;

const Pop = styled.div`
  position: absolute;
  bottom: calc(100% + 4px);
  left: 0;
  z-index: 20;
  min-width: min(460px, 100%);
  max-width: 100%;
  border: 2px solid #000000;
  background: #0c0c10;
  ${onDark}
  animation: ${unroll} 120ms steps(5);

  & > p {
    padding: 4px 14px 6px;
    color: #a0a4b0;
    overflow-wrap: anywhere;
  }

  & > p > b { color: #ffff55; }
  & > p[data-bad] { color: #ff8a7a; }
  & > ul + p { border-top: 2px solid rgb(255 255 255 / 0.14); }

  ${media.phone} { right: 0; }
`;

const List = styled.ul`
  max-height: min(286px, 38dvh);
  padding: 4px 0;
  ${scroll}
`;

const Item = styled.li`
  display: flex;
  align-items: baseline;
  gap: 24px;
  min-height: 28px;
  padding: 2px 14px;
  color: #b9bcc8;
  cursor: pointer;

  & > span { flex: none; max-width: 100%; overflow-wrap: anywhere; }
  & > small { flex: 1; overflow: hidden; color: #9a9eaa; font-size: inherit; text-align: end; text-overflow: ellipsis; white-space: nowrap; }

  &[aria-selected="true"] {
    background: rgb(255 255 255 / 0.12);
    color: #ffff55;
  }

  ${media.touch} { min-height: 44px; align-items: center; }
`;

export interface TypingHandle {
  /** 填进去、把光标放在最后，不发。 */
  fill: (text: string) => void;
}

export interface TypingProps {
  /** 没开着：能看不能发。 */
  off: boolean;
  /** 不能发的时候框里写什么。 */
  why: string;
  ref?: Ref<TypingHandle>;
}

/**
 * 聊天框底下那一行。`/` 开头是命令，别的话说给大家听，和游戏里一样：Tab 补全，上下键在补全里走，没有补全时
 * 翻以前发过的；Esc 先收起补全。
 *
 * The chat line. A slash starts a command and anything else is said to everyone, as in the game.
 */
export function Typing({ off, why, ref }: TypingProps) {
  const id = useId();
  const { read, known } = useKnown();
  const [text, setText] = useState("");
  const [cursor, setCursor] = useState(0);
  const [focused, setFocused] = useState(false);
  const [at, setAt] = useState(0);
  /** 收起来了，再打字才出来。 */
  const [folded, setFolded] = useState(false);
  /** 在翻第几条以前发过的，-1 是没在翻；翻之前打的留着。 */
  const [past, setPast] = useState(-1);
  const draft = useRef("");
  const [slid, setSlid] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLUListElement>(null);
  /** 输入法正在拼字。 / An input method is composing. */
  const composing = useRef(false);
  const [spelling, setSpelling] = useState(false);

  /** 改了字以后光标该在哪。画之前就放好，接着打的字才不会插错地方。 / Placed before paint, ahead of the next key. */
  const caret = useRef<number | null>(null);
  useLayoutEffect(() => {
    if (caret.current === null || !input.current) return;
    input.current.setSelectionRange(caret.current, caret.current);
    setSlid(input.current.scrollLeft);
    caret.current = null;
  });

  const slash = text.startsWith("/");
  const reading = useMemo((): Reading | null => {
    if (!read || !slash) return null;
    return read(text.slice(1), Math.max(0, cursor - 1), known);
  }, [read, known, text, slash, cursor]);
  /** 忘了打斜杠：这句话整个是一条命令。 / A whole command without its slash. */
  const meant = useMemo(() => !slash && read && /^[a-z]/.test(text) && read(text.trim(), text.trim().length, known).ready, [read, known, text, slash]);

  const open = focused && !off && !folded && past < 0 && !spelling;
  const options = open && reading ? reading.options : [];
  const pick = Math.min(at, options.length - 1);
  const shown = open && (options.length > 0 || (reading && (reading.error || (reading.usage.length > 0 && !(reading.ready && reading.usage.length === 1)))) || meant);
  const chosen = options[pick] as Option | undefined;
  const ending = cursor === text.length;
  /** 灰色的下半截：回头按 Tab 会补上什么。 */
  const ghost = open && ending && chosen && chosen.text.startsWith(text.slice(1 + chosen.from)) ? chosen.text.slice(text.length - 1 - chosen.from) : "";

  const write = (next: string, to = next.length) => {
    setText(next);
    setCursor(to);
    setAt(0);
    setPast(-1);
    setFolded(false);
    caret.current = to;
  };
  useImperativeHandle(ref, () => ({
    fill(next) {
      write(next);
      input.current?.focus();
    },
  }));

  const take = (option: Option) => {
    clickSound(1.3);
    const head = text.slice(0, 1 + option.from) + option.text;
    const rest = text.slice(cursor);
    const gap = option.more && !rest.startsWith(" ") ? " " : "";
    write(head + gap + rest, head.length + (option.more ? 1 : 0));
    input.current?.focus();
  };

  const go = (event?: FormEvent) => {
    event?.preventDefault();
    if (off || composing.current || !text.trim() || text.trim() === "/") return;
    clickSound(1.1);
    void send(text, reading?.error?.why);
    write("");
  };

  const recall = (to: number) => {
    const sent = history();
    if (to < -1 || to >= sent.length) return;
    if (past < 0) draft.current = text;
    const next = to < 0 ? draft.current : sent[to];
    setPast(to);
    setText(next);
    setCursor(next.length);
    caret.current = next.length;
  };

  const keys = (event: KeyboardEvent<HTMLInputElement>) => {
    // Safari 选完字的那一下回车不说在拼字，只给得出 229。 / Safari reports only 229 for that Enter.
    if (composing.current || event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229) {
      if (event.key === "Enter") event.preventDefault();
      return;
    }
    const way = { ArrowUp: -1, ArrowDown: 1 }[event.key];
    if (way) {
      event.preventDefault();
      if (options.length > 1) setAt((pick + way + options.length) % options.length);
      else recall(past - way);
    } else if (event.key === "Tab" && !event.shiftKey && chosen) {
      event.preventDefault();
      take(chosen);
    } else if (event.key === "Tab" && !event.shiftKey && open && meant) {
      event.preventDefault();
      write(`/${text.trim()}`);
    } else if (event.key === "Escape" && (shown || text)) {
      event.preventDefault();
      if (shown) setFolded(true);
      else write("");
    }
  };

  useLayoutEffect(() => {
    list.current?.children[pick]?.scrollIntoView({ block: "nearest" });
  }, [pick, options]);

  // 和游戏里一样，按 / 就开始打命令。 / Slash starts a command, as in the game.
  useEffect(() => {
    if (off) return;
    const key = (event: globalThis.KeyboardEvent) => {
      if (event.key !== "/" || event.ctrlKey || event.metaKey || event.altKey || document.getElementById("root")?.inert) return;
      if ((event.target as Element | null)?.closest?.("input, textarea, select, [contenteditable], [role='menu'], [role='listbox']")) return;
      event.preventDefault();
      if (!input.current?.value) write("/");
      input.current?.focus();
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [off]);

  const pieces: { tone: string; text: string }[] = [];
  if (reading) {
    let done = 0;
    for (const { from, to, tone } of [{ from: -1, to: 0, tone: "word" }, ...reading.parts]) {
      if (1 + from > done) pieces.push({ tone: "word", text: text.slice(done, 1 + from) });
      pieces.push({ tone, text: text.slice(1 + from, 1 + to) });
      done = 1 + to;
    }
    if (done < text.length) pieces.push({ tone: "word", text: text.slice(done) });
  } else pieces.push({ tone: "word", text });

  return (
    <Form onSubmit={go}>
      {shown && (
        <Pop>
          {options.length > 0 && (
            <List ref={list} id={`${id}-list`} role="listbox" aria-label={t("能接着写的", "What may follow")}>
              {options.map((option, index) => (
                <Item
                  key={option.text}
                  id={`${id}-${index}`}
                  role="option"
                  aria-selected={index === pick}
                  onPointerMove={(event) => event.pointerType === "mouse" && index !== pick && setAt(index)}
                  onPointerDown={(event) => event.preventDefault()}
                  onClick={() => take(option)}
                >
                  <span>{option.from ? option.text : `/${option.text}`}</span>
                  <small>{option.hint}</small>
                </Item>
              ))}
            </List>
          )}
          {reading?.error ? (
            <p data-bad id={`${id}-note`}>{reading.error.why}</p>
          ) : reading?.usage.length ? (
            <p id={`${id}-note`}><b>{reading.usage[0]}</b>{reading.usage.slice(1).map((each) => ` ${each}`)}</p>
          ) : meant ? (
            <p id={`${id}-note`}>{t(<>这句会<b>说给大家听</b>。想当命令执行，按 Tab 在前面加上 /</>, <>This will be <b>said to everyone</b>. To run it as a command, press Tab to put a / in front</>)}</p>
          ) : null}
        </Pop>
      )}
      <Field data-off={off ? "" : undefined}>
        <Paint aria-hidden>
          <span style={{ transform: `translateX(${-slid}px)` }}>
            {text || spelling
              ? <>{pieces.map((piece, index) => <i key={index} data-tone={piece.tone}>{piece.text}</i>)}<i data-tone="ghost">{ghost}</i></>
              : <i data-tone="ghost">{off ? why : t("说句话，或者打 / 用命令", "Say something, or type / for commands")}</i>}
          </span>
        </Paint>
        <Typed
          ref={input}
          value={text}
          disabled={off}
          spellCheck={false}
          autoComplete="off"
          autoCapitalize="off"
          autoCorrect="off"
          enterKeyHint="send"
          maxLength={32500}
          role="combobox"
          aria-label={off ? why : t("说话，或者打 / 用命令", "Say something, or type / for commands")}
          aria-autocomplete="list"
          aria-expanded={options.length > 0}
          aria-controls={options.length ? `${id}-list` : undefined}
          aria-activedescendant={chosen ? `${id}-${pick}` : undefined}
          aria-describedby={shown ? `${id}-note` : undefined}
          aria-invalid={reading?.error ? true : undefined}
          onChange={(event) => {
            setText(event.target.value);
            setCursor(event.target.selectionStart ?? event.target.value.length);
            setAt(0);
            setPast(-1);
            setFolded(false);
            setSlid(event.target.scrollLeft);
          }}
          onSelect={(event) => {
            setCursor(event.currentTarget.selectionStart ?? 0);
            setSlid(event.currentTarget.scrollLeft);
          }}
          onScroll={(event) => setSlid(event.currentTarget.scrollLeft)}
          onKeyDown={keys}
          onCompositionStart={() => {
            composing.current = true;
            setSpelling(true);
          }}
          onCompositionEnd={() => {
            composing.current = false;
            setSpelling(false);
          }}
          onFocus={() => setFocused(true)}
          onBlur={() => setFocused(false)}
        />
      </Field>
      <Button type="submit" disabled={off || !text.trim() || text.trim() === "/"}>
        {slash ? t("执行", "Run") : t("说", "Say")}
      </Button>
    </Form>
  );
}
