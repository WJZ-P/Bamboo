import { type KeyboardEvent, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import styled from "styled-components";

import { Glyph } from "../../art/Pix";
import { readList, writeList } from "../../state/prefs";
import { useServer } from "../../state/ServerContext";
import { appear } from "../../theme/mixins";
import { Button } from "../ui";
import { send } from "./answers";
import type { Option } from "./grammar";
import { useKnown } from "./useKnown";

/**
 * 控制台最下面的命令输入栏，样子像游戏里的聊天栏。
 *
 * 回车发送，上下键翻历史（存在 localStorage，最多 50 条）；打字时上面照命令树浮出接下来能写的、是做什么的，
 * 写错了说错在哪，Tab 补全。命令交给服务器控制台执行，权限和命令行版的终端一样，结果显示在上面一小块里。
 *
 * The command line under the log, styled like the in-game chat bar: Enter sends, the arrow keys
 * walk the history, and the popup offers what may follow by the official command tree.
 */
const HISTORY_KEY = "bamboo.console.history";
const HISTORY_LIMIT = 50;

const Bar = styled.form`
  position: relative;
  display: flex;
  flex: none;
  gap: 8px;
  margin-top: var(--gap);
`;

const Field = styled.label<{ $disabled: boolean }>`
  display: flex;
  flex: 1;
  align-items: center;
  gap: 8px;
  min-width: 0;
  height: 40px;
  padding: 0 10px;
  border: 2px solid ${({ theme }) => theme.color.fieldBorder};
  background: ${({theme})=>theme.light ? theme.color.field : "rgba(0,0,0,.72)"};
  color: ${({ theme, $disabled }) => ($disabled ? theme.color.textFaint : theme.color.green)};
  cursor: text;

  &:focus-within {
    border-color: ${({ theme }) => theme.color.edge};
  }
`;

const Input = styled.input`
  flex: 1;
  min-width: 0;
  height: 100%;
  padding: 0;
  border: 0;
  background: none;
  color: ${({ theme }) => theme.color.text};
  outline: none;
  user-select: text;

  &::placeholder {
    color: ${({ theme }) => theme.color.textFaint};
  }

  &:placeholder-shown { text-overflow: ellipsis; }
`;

const Popup = styled.div`
  ${appear}
  position: absolute;
  bottom: 44px;
  left: 0;
  z-index: 5;
  min-width: min(360px, 100%);
  max-width: 100%;
  padding: 2px;
  border: 2px solid ${({ theme }) => theme.color.ink};
  background: ${({ theme }) => theme.light ? theme.color.screenSolid : "rgba(8, 9, 14, 0.96)"};
  box-shadow: 4px 4px 0 0 rgba(0, 0, 0, 0.45);
  p {
    border-top: 2px solid ${({ theme }) => theme.color.rule};
    padding: 5px 8px;
    font-size: 14px;
    color: ${({ theme }) => theme.color.textDim};
    overflow-wrap: anywhere;
    &:first-child { border-top: 0; }
    &[data-bad] { color: ${({ theme }) => theme.color.red}; }
    b { font-weight: normal; color: ${({ theme }) => theme.color.gold}; }
  }
`;

const Suggestions = styled.ul`
  max-height: min(34dvh, 240px);
  overflow-y: auto;
  margin: 0;
  padding: 0;
  list-style: none;
`;

const Suggestion = styled.li<{ $active: boolean }>`
  display: flex;
  justify-content: space-between;
  gap: 24px;
  min-height: 30px;
  padding: 0 8px;
  background: ${({ theme, $active }) => ($active ? theme.color.bamboo.face : "transparent")};
  color: ${({ theme, $active }) => ($active ? theme.color.bamboo.text : theme.color.text)};
  align-items: center;
  line-height: 22px;
  overflow-wrap: anywhere;
  @media (max-width: 600px) {
    flex-direction: column;
    align-items: stretch;
    gap: 0;
    padding-block: 4px;
    min-height: 40px;
  }
  cursor: pointer;
`;

const SuggestionHint = styled.span<{ $active: boolean }>`
  text-align: right;
  font-size: 14px;
  max-width: 58%;
  color: ${({ theme, $active }) => ($active ? "#e6ffd6" : theme.color.textFaint)};
  @media (max-width: 600px) {
    max-width: 100%;
    font-size: 12px;
    line-height: 16px;
    text-align: left;
  }
`;

export function CommandBar() {
  const { phase } = useServer();
  const [text, setText] = useState("");
  /** 光标在第几个字，补全看它前面的。 */
  const [caret, setCaret] = useState(0);
  const [focused, setFocused] = useState(false);
  const [active, setActive] = useState(0);
  const [composing, setComposing] = useState(false);
  /** 按 Esc 收起来了，再打字才出来。 */
  const [folded, setFolded] = useState(false);
  const listId = useId();
  const listRef = useRef<HTMLUListElement>(null);
  /** 正在翻的历史位置，-1 表示没在翻；翻之前打的字留在 `stash` 里。 */
  const [cursor, setCursor] = useState(-1);
  const stash = useRef("");
  const history = useRef<string[]>(readList(HISTORY_KEY));
  const inputRef = useRef<HTMLInputElement>(null);
  const running = phase === "running";
  const { read, known } = useKnown(running && focused, text);

  /** 填进去以后光标该在哪。画之前就放好，接着打的字才不会插错地方。 / Placed before paint. */
  const placing = useRef<number | null>(null);
  useLayoutEffect(() => {
    if (placing.current === null) return;
    inputRef.current?.setSelectionRange(placing.current, placing.current);
    placing.current = null;
  });
  const write = (next: string, to = next.length) => {
    setText(next);
    setCaret(to);
    setActive(0);
    setFolded(false);
    placing.current = to;
  };

  // 和游戏里一样，按 / 就开始打命令。 / Slash starts a command, as it does in the game.
  useEffect(() => {
    if (!running) return;
    const onKey = (event: globalThis.KeyboardEvent) => {
      const target = event.target as HTMLElement | null;
      if (
        event.key !== "/" || event.ctrlKey || event.metaKey || event.altKey ||
        document.querySelector('[role="dialog"]') ||
        target?.closest("input, textarea, select, [contenteditable]")
      ) return;
      event.preventDefault();
      if (!inputRef.current?.value) write("/");
      inputRef.current?.focus();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [running]);

  const slash = text.startsWith("/") ? 1 : 0;
  const reading = useMemo(
    () => (read && text ? read(text.slice(slash), Math.max(0, caret - slash), known) : null),
    [read, known, text, slash, caret],
  );
  const open = focused && running && !composing && !folded && cursor < 0 && reading !== null;
  const matches = open ? reading.options : [];
  const error = open ? reading.error : null;
  // 能执行了、只剩当前这一项时不再重复它的名字。 / Nothing to add once the command is complete.
  const usage = open && !error && !(reading.ready && reading.usage.length <= 1) ? reading.usage : [];
  const showPopup = matches.length > 0 || error !== null || usage.length > 0;
  const activeIndex = Math.min(active, matches.length - 1);
  const hasPlugin = matches.some((option) => option.from === 0 && option.text.includes(":"));

  /** 换掉正在写的那一段，后面还有要写的就带上空格。 */
  const complete = (option: Option) => {
    const head = text.slice(0, slash + option.from) + option.text;
    const rest = text.slice(caret);
    write(head + (option.more && !rest.startsWith(" ") ? " " : "") + rest, head.length + (option.more ? 1 : 0));
    inputRef.current?.focus();
    listRef.current?.scrollTo({ top: 0 });
  };

  const move = (delta: number) => {
    const next = (activeIndex + delta + matches.length) % matches.length;
    setActive(next);
    listRef.current?.children[next]?.scrollIntoView({ block: "nearest" });
  };

  const submit = () => {
    const command = text.trim();
    if (!command || command === "/" || !running || composing) return;
    history.current = [command, ...history.current.filter((item) => item !== command)].slice(0, HISTORY_LIMIT);
    writeList(HISTORY_KEY, history.current);
    write("");
    setCursor(-1);
    void send(command, reading?.error?.why);
  };

  const recall = (next: number) => {
    if (next < -1 || next >= history.current.length) {
      return;
    }
    if (cursor === -1) {
      stash.current = text;
    }
    setCursor(next);
    write(next === -1 ? stash.current : history.current[next]);
  };

  const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (composing || event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229) return;
    if (event.key === "Tab" && !event.shiftKey && matches.length > 0) {
      event.preventDefault();
      complete(matches[activeIndex]);
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      if (matches.length > 0) {
        move(-1);
      } else {
        recall(cursor + 1);
      }
    } else if (event.key === "ArrowDown") {
      event.preventDefault();
      if (matches.length > 0) {
        move(1);
      } else {
        recall(cursor - 1);
      }
    } else if (event.key === "Escape") {
      if (showPopup) return setFolded(true);
      write("");
      setCursor(-1);
    }
  };

  return (
    <Bar
      onSubmit={(event) => {
        event.preventDefault();
        submit();
      }}
    >
      {showPopup && (
        <Popup>
          {matches.length > 0 && <Suggestions ref={listRef} id={listId} role="listbox" aria-label="命令补全">
            {matches.map((command, index) => (
              <Suggestion
                key={command.text}
                id={`${listId}-${index}`}
                role="option"
                aria-selected={index === activeIndex}
                $active={index === activeIndex}
                onPointerMove={event => { if (event.pointerType === "mouse") setActive(index); }}
                onPointerDown={event => event.preventDefault()}
                onClick={() => complete(command)}
              >
                <span>{command.from === 0 && slash > 0 && "/"}{command.text}</span>
                <SuggestionHint $active={index === activeIndex}>{command.hint}</SuggestionHint>
              </Suggestion>
            ))}
          </Suggestions>}
          {error ? <p data-bad="" id={`${listId}-note`}>{error.why}</p>
            : usage.length > 0 ? <p id={`${listId}-note`}><b>{usage[0]}</b>{usage.slice(1).map((each) => ` ${each}`)}</p>
            : hasPlugin && <p id={`${listId}-note`}>部分插件命令只有玩家能用。点选或 Tab 只填入。</p>}
        </Popup>
      )}
      <Field $disabled={!running}>
        <Glyph name="chevronRight" />
        <Input
          ref={inputRef}
          value={text}
          disabled={!running}
          spellCheck={false}
          autoComplete="off"
          aria-label="服务器命令"
          role="combobox"
          aria-autocomplete="list"
          aria-expanded={matches.length > 0}
          aria-controls={matches.length > 0 ? listId : undefined}
          aria-activedescendant={matches.length > 0 ? `${listId}-${activeIndex}` : undefined}
          aria-invalid={error !== null}
          aria-describedby={showPopup ? `${listId}-note` : undefined}
          placeholder={running ? "输入命令，按 / 直接开始；Tab 补全，上下键翻历史" : "服务器启动后才能发命令"}
          onChange={(event) => {
            setText(event.target.value);
            setCaret(event.target.selectionStart ?? event.target.value.length);
            setCursor(-1);
            setActive(0);
            setFolded(false);
            listRef.current?.scrollTo({ top: 0 });
          }}
          onSelect={(event) => setCaret(event.currentTarget.selectionStart ?? 0)}
          onKeyDown={onKeyDown}
          onCompositionStart={() => setComposing(true)}
          onCompositionEnd={() => setComposing(false)}
          onFocus={() => setFocused(true)}
          onBlur={() => setFocused(false)}
        />
      </Field>
      <Button type="submit" $variant="bamboo" disabled={!running || !text.trim() || text.trim() === "/"}>
        <Glyph name="enter" />
        发送
      </Button>
    </Bar>
  );
}
