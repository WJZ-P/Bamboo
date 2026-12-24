import { type KeyboardEvent, useEffect, useId, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import styled, { keyframes } from "styled-components";

import { knownPlayers } from "../api";
import { pluginSuggestions } from "../components/console/commandSuggestions";
import { t } from "../i18n";
import { plugins } from "../state/lists";
import { players } from "../state/players";
import { server } from "../state/server";
import { createStore } from "../state/store";
import { FIELDS } from "../settings/fields";
import { clickSound, cut, Head, Icon, type IconName, media, onDark, scroll } from "../ui";
import { useLayer } from "../ui/layers";
import { PLACES } from "./Hud";
import { askRestart, askStop, backUpNow, canBackUp, startNow } from "./power";
import { go, type PageId } from "./route";
import { type Entry, type Person, search, type Target } from "./finder";

const open = createStore(false);
export const openSearch = () => open.set(true);
const close = () => open.set(false);

const rise = keyframes`
  from { transform: translateY(24px); opacity: 0; }
`;

const Veil = styled.div`
  position: fixed;
  inset: 0;
  z-index: 40;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: flex-end;
  padding: 60px 12px 24px;
  background: rgb(0 0 0 / 0.5);

  /* 手机上键盘从底下上来，搜索就贴着顶。 / The keyboard takes the bottom on phones. */
  ${media.phone} {
    flex-direction: column-reverse;
    padding: calc(8px + env(safe-area-inset-top)) 8px 8px;
  }
`;

const Chat = styled.div`
  display: flex;
  flex-direction: column;
  gap: 6px;
  width: min(760px, 100%);
  min-height: 0;
  ${onDark}
  animation: ${rise} 140ms var(--out);

  ${media.phone} {
    flex-direction: column-reverse;
  }
`;

const Found = styled.ul`
  min-height: 0;
  max-height: min(56dvh, 460px);
  border: 2px solid #000000;
  background: rgb(8 9 14 / 0.94);
  ${scroll}
`;

const Row = styled.li`
  display: flex;
  align-items: center;
  gap: 12px;
  height: 40px;
  padding: 0 14px 0 10px;
  color: #d6d8e0;
  cursor: pointer;

  /* 选中的是黄字，和聊天栏补全一样。 */
  &[aria-selected="true"] {
    background: rgb(255 255 255 / 0.13);
    color: #ffff55;
  }

  & > i {
    display: grid;
    flex: none;
    place-items: center;
    width: 32px;
  }

  & > span {
    flex: 1;
    ${cut}
  }

  & > small {
    flex: 0 1 auto;
    max-width: 50%;
    color: var(--dim);
    font-size: 14px;
    ${cut}
  }

  ${media.touch} {
    height: 48px;
  }
`;

const Nothing = styled.p`
  padding: 12px 14px;
  border: 2px solid #000000;
  background: rgb(8 9 14 / 0.94);
  color: var(--dim);
`;

const Line = styled.label`
  display: flex;
  flex: none;
  align-items: center;
  gap: 12px;
  height: 52px;
  padding: 0 14px;
  border: 2px solid var(--edge);
  background: rgb(0 0 0 / 0.86);

  & > input {
    flex: 1;
    min-width: 0;
    height: 100%;
    outline: none;
  }

  & > small {
    color: var(--dim);
    font-size: 14px;
  }

  ${media.phone} {
    & > small { display: none; }
  }
`;

const DEED_ICONS: Record<Extract<Target, { kind: "deed" }>["id"], IconName> = {
  start: "play", stop: "stop", restart: "restart", backup: "chest",
};
function Picture({ target }: { target: Target }) {
  if (target.kind === "player") return <Head id={target.uuid} size={24} away={!target.online} />;
  const icon: IconName = target.kind === "place" ? (target.to[1] === "backups" ? "chest" : PLACES[target.to[0] as PageId].icon)
    : target.kind === "deed" ? DEED_ICONS[target.id]
    : target.kind === "setting" ? "gear"
    : target.kind === "rule" ? "scroll"
    : "terminal";
  return <Icon name={icon} />;
}

const deeds = { start: startNow, stop: askStop, restart: askRestart, backup: backUpNow };
function choose(target: Target) {
  close();
  switch (target.kind) {
    case "place":
      return go(target.to[0] as PageId, ...target.to.slice(1));
    case "setting":
      return go("settings", FIELDS.find(({ key }) => key === target.key)?.group ?? "basic", target.key);
    case "rule":
      return go("world", "rules", target.id);
    case "player":
      return go("players", target.uuid);
    case "command":
      // 只填进去，不替人执行。 / Filled in, never sent for you.
      return go("console", { line: `/${target.line}` });
    case "deed":
      return void deeds[target.id]();
  }
}

/** 来过、现在不在的人，停下手 150 毫秒才去问。 */
function useAway(typed: string) {
  const [found, setFound] = useState<readonly Person[]>([]);
  const query = typed.trim();
  useEffect(() => {
    if (!query || query.startsWith("/")) return setFound([]);
    let gone = false;
    const timer = window.setTimeout(() => {
      knownPlayers(query, null, 8).then(
        ({ players: list }) => !gone && setFound(list.map(({ uuid, name }) => ({ uuid, name, online: false }))),
        () => !gone && setFound([]),
      );
    }, 150);
    return () => {
      gone = true;
      window.clearTimeout(timer);
    };
  }, [query]);
  return found;
}

function Panel() {
  const [typed, setTyped] = useState("");
  const [at, setAt] = useState(0);
  const box = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLUListElement>(null);
  const id = useId();
  const online = players.use((view) => view.list);
  const state = server.use((view) => view.snapshot?.state);
  const { value: installed } = plugins.useAnswer();
  const away = useAway(typed);
  useLayer(box, { modal: true, onClose: close });

  const found = useMemo(() => {
    const here = new Set(online.map(({ uuid }) => uuid));
    return search(typed, {
      people: [...online.map(({ uuid, name }) => ({ uuid, name, online: true })), ...away.filter(({ uuid }) => !here.has(uuid))],
      able: state === "running" ? ["restart", "stop", "backup"] : state === "stopped" ? ["start", ...(canBackUp() ? ["backup"] : [])] : [],
      plugins: installed ? pluginSuggestions(installed) : [],
    });
  }, [typed, online, away, state, installed]);
  const chosen = Math.min(at, found.length - 1);

  const move = (to: number) => {
    const next = (to + found.length) % found.length;
    setAt(next);
    list.current?.children[next]?.scrollIntoView({ block: "nearest" });
  };
  const onKeyDown = (event: KeyboardEvent) => {
    if (event.nativeEvent.isComposing || event.keyCode === 229 || !found.length) return;
    const pick: Entry | undefined = found[chosen];
    if (event.key === "ArrowDown") move(chosen + 1);
    else if (event.key === "ArrowUp") move(chosen - 1);
    else if (event.key === "Enter" && pick) choose(pick.target);
    // Tab 补全，和聊天栏一样；命令后面可以接着填。 / Tab completes, so arguments can follow.
    else if (event.key === "Tab" && !event.shiftKey && pick) {
      setTyped(pick.target.kind === "command" ? `/${pick.target.line}` : pick.name);
      setAt(0);
    } else return;
    event.preventDefault();
  };

  return createPortal(
    <Veil onClick={(event) => event.target === event.currentTarget && close()}>
      <Chat ref={box} role="dialog" aria-modal="true" aria-label={t("搜索", "Search")}>
        {found.length ? (
          <Found ref={list} id={`${id}-list`} role="listbox" aria-label={t("找到的", "Results")}>
            {found.map(({ target, name, hint }, index) => (
              <Row
                key={JSON.stringify(target)}
                id={`${id}-${index}`}
                role="option"
                aria-selected={index === chosen}
                onPointerMove={(event) => event.pointerType === "mouse" && index !== chosen && setAt(index)}
                onPointerDown={(event) => event.preventDefault()}
                onClick={() => {
                  clickSound();
                  choose(target);
                }}
              >
                <i><Picture target={target} /></i>
                <span>{name}</span>
                <small>{hint}</small>
              </Row>
            ))}
          </Found>
        ) : <Nothing role="status">{t(`没找到「${typed.trim()}」。换个说法，或者打 / 找命令。`, `Nothing for “${typed.trim()}”. Try other words, or type / for commands.`)}</Nothing>}
        <Line>
          <Icon name="search" />
          <input
            data-autofocus
            value={typed}
            spellCheck={false}
            autoComplete="off"
            enterKeyHint="go"
            role="combobox"
            aria-label={t("找玩家、设置、规则、页面、命令", "Find players, settings, rules, pages and commands")}
            aria-expanded={found.length > 0}
            aria-controls={`${id}-list`}
            aria-activedescendant={found.length ? `${id}-${chosen}` : undefined}
            placeholder={t("找玩家、设置、规则，打 / 找命令", "Players, settings, rules, or / for commands")}
            onChange={(event) => {
              setTyped(event.target.value);
              setAt(0);
              list.current?.scrollTo({ top: 0 });
            }}
            onKeyDown={onKeyDown}
          />
          <small>{t("Tab 补全，回车去", "Tab completes, Enter goes")}</small>
        </Line>
      </Chat>
    </Veil>,
    document.body,
  );
}

/** 全局搜索，Ctrl/⌘ K 打开，再按一次收起。 / Ctrl/⌘ K opens and closes it. */
export function Search() {
  const on = open.use((value) => value);
  useEffect(() => {
    const key = (event: globalThis.KeyboardEvent) => {
      if (!(event.ctrlKey || event.metaKey) || event.altKey || event.shiftKey || event.key.toLowerCase() !== "k") return;
      event.preventDefault();
      // 有弹窗开着就先把那个办完。 / A dialog already open comes first.
      if (open.get()) close();
      else if (!document.getElementById("root")?.inert) openSearch();
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, []);
  return on ? <Panel /> : null;
}
