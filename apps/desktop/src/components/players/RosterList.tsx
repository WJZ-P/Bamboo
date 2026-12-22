import { type FormEvent, type ReactNode, useId, useState } from "react";
import styled from "styled-components";

import type { BanDetail } from "../../api/bamboo";
import { avatarOf } from "../../art/avatar";
import { isPlayerName } from "../../lib/playerActions";
import { useServer } from "../../state/ServerContext";
import { toastStore } from "../../state/toastStore";
import type { RosterControl } from "../../state/useRosters";
import { textShadow, wellSurface } from "../../theme/mixins";
import { Button, StateMessage, TextInput } from "../ui";
import { BanDialog } from "./BanDialog";
import { DeopDialog } from "./ManagePlayerDialog";

export type RosterTab = "whitelist" | "operators" | "bans";

/** 一次最多画这么多行，再多靠搜索。 */
const SHOWN = 300;

const Scroll = styled.div`
  flex: 1;
  min-height: 0;
  margin-right: -8px;
  padding-right: 8px;
  overflow-y: auto;
  overflow-wrap: anywhere;
`;

const Lead = styled.div`
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px 12px;
  margin-bottom: var(--gap);
  p { flex: 1 1 260px; color: ${({ theme }) => theme.color.textDim}; line-height: 1.5; }
`;

const AddForm = styled.form`
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  margin-bottom: var(--gap);
  input { flex: 1 1 180px; min-width: 0; }
  p { flex-basis: 100%; color: ${({ theme }) => theme.color.red}; }
`;

const Rows = styled.ul`
  display: grid;
  gap: 6px;
  margin: 0 0 var(--gap);
  padding: 0;
  list-style: none;
`;

const Row = styled.li`
  ${wellSurface}
  display: flex;
  align-items: center;
  gap: var(--gap);
  padding: 8px var(--gap);
  content-visibility: auto;
  contain-intrinsic-size: auto 60px;

  img { display: block; flex: none; width: 40px; height: 40px; }
  div { flex: 1; min-width: 0; line-height: 1.45; }
  b { font-weight: normal; font-size: 18px; ${textShadow()} }
  small { display: block; color: ${({ theme }) => theme.color.textDim}; font-size: ${({ theme }) => theme.font.tiny}; user-select: text; }
`;

const Section = styled.h3`
  margin-bottom: 6px;
  color: ${({ theme }) => theme.color.green};
  font-size: 18px;
`;

const dateFormat = new Intl.DateTimeFormat("zh-CN", {
  year: "numeric", month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit", hour12: false,
});

type Entry = { id: string; name: string; level?: number } & Partial<BanDetail>;

const banText = ({ reason, expiresAtMs }: Partial<BanDetail>) =>
  `${reason ? `理由：${reason}` : "没有写理由"} · ${expiresAtMs ? `到 ${dateFormat.format(expiresAtMs)}` : "永久"}`;

const EMPTY: Record<RosterTab, { title: string; hint: string }> = {
  whitelist: { title: "白名单是空的", hint: "打开白名单之后，只有名单里的人和管理员能进服。" },
  operators: { title: "还没有管理员", hint: "管理员能在游戏里用所有命令。" },
  bans: { title: "没有封禁任何人", hint: "被封禁的玩家进不了服，可以随时解除。" },
};

const ADD: Record<RosterTab, string> = { whitelist: "加进白名单", operators: "设为管理员", bans: "封禁…" };

/** 白名单、管理员、封禁：不在线的人也在这里加、看和解除。 */
export function RosterList({ tab, query, control }: { tab: RosterTab; query: string; control: RosterControl }) {
  const { settings, runCommand } = useServer();
  const { rosters, error, busy, live, load, change } = control;
  const [name, setName] = useState("");
  const [banning, setBanning] = useState<string | null>(null);
  const [deop, setDeop] = useState<{ id: string; name: string } | null>(null);
  const [switching, setSwitching] = useState(false);
  const field = useId();

  if (!rosters) {
    return error ? (
      <StateMessage icon="warning" title="读取名单失败" hint={error}>
        <Button type="button" onClick={() => void load()}>重新读取</Button>
      </StateMessage>
    ) : <StateMessage icon="clock" title="正在读取名单" />;
  }

  const entries: Entry[] = rosters[tab];
  const matches = (text: string) => text.toLowerCase().includes(query);
  const found = query ? entries.filter(entry => matches(entry.name) || matches(entry.id)) : entries;
  const ipBans = tab !== "bans" ? [] : query ? rosters.ipBans.filter(entry => matches(entry.ip)) : rosters.ipBans;
  const disabled = busy || !live;

  const typed = name.trim();
  const nameError = typed && !isPlayerName(typed) ? "玩家名字是 1–16 个英文字母、数字或符号，中间没有空格。" : "";
  const nameHint = settings?.forwarding !== "off"
    ? "进过服的玩家名字"
    : settings.onlineMode ? "正版玩家名字" : "玩家名字，大小写要一样";

  const add = async (event: FormEvent) => {
    event.preventDefault();
    if (!typed || nameError || disabled) return;
    const same = entries.find(entry => entry.name.toLowerCase() === typed.toLowerCase());
    if (same) {
      toastStore.push({ kind: "info", title: "已经在名单里了", body: same.name, avatar: same.id });
      return;
    }
    if (tab === "bans") {
      setBanning(typed);
      return;
    }
    const title = tab === "operators" ? "已设为管理员" : "已加进白名单";
    if (await change({ list: tab, add: true, name: typed }, { title, body: typed })) setName("");
  };

  // 和在控制台输入 whitelist on / off 是同一条路，开关会写回 server.properties。
  const toggleWhitelist = async () => {
    setSwitching(true);
    if (await runCommand(rosters.whitelistOn ? "whitelist off" : "whitelist on")) await load();
    setSwitching(false);
  };

  const remove = (entry: { id: string; name: string }): ReactNode => {
    const who = { body: entry.name, avatar: entry.id };
    if (tab === "operators") {
      return <Button type="button" $size="small" disabled={disabled} aria-haspopup="dialog"
        aria-label={`撤销管理员 ${entry.name}`} onClick={() => setDeop(entry)}>撤销</Button>;
    }
    const [label, title] = tab === "bans" ? ["解除", "已解除封禁"] : ["移出", "已移出白名单"];
    return <Button type="button" $size="small" disabled={disabled} aria-label={`${label} ${entry.name}`}
      onClick={() => void change({ list: tab, add: false, id: entry.id }, { title, ...who })}>{label}</Button>;
  };

  return (
    <Scroll>
      {tab === "whitelist" && (
        <Lead>
          <p>
            {rosters.whitelistOn
              ? "白名单开着：只有名单里的人和管理员能进服。"
              : "白名单关着：谁都能进服，这份名单暂时不起作用。"}
          </p>
          {live && <Button type="button" $size="small" $variant={rosters.whitelistOn ? "stone" : "bamboo"}
            disabled={disabled || switching} onClick={() => void toggleWhitelist()}>
            {rosters.whitelistOn ? "关闭白名单" : "打开白名单"}
          </Button>}
        </Lead>
      )}
      {!live && <Lead><p>服务器没有在运行，这里只能看。启动之后才能改名单。</p></Lead>}
      {error && <Lead><p role="alert">读取名单失败：{error}</p><Button type="button" $size="small" onClick={() => void load()}>重新读取</Button></Lead>}
      {live && (
        <AddForm onSubmit={event => void add(event)}>
          <TextInput id={field} value={name} aria-label="玩家名字" placeholder={nameHint} spellCheck={false}
            autoComplete="off" autoCapitalize="off" aria-invalid={!!nameError}
            aria-describedby={nameError ? `${field}-error` : undefined}
            onChange={event => setName(event.target.value)} />
          <Button type="submit" $variant={tab === "bans" ? "redstone" : "bamboo"}
            disabled={disabled || !typed || !!nameError}>{busy ? "请稍等…" : ADD[tab]}</Button>
          {nameError && <p id={`${field}-error`} role="alert">{nameError}</p>}
        </AddForm>
      )}
      {found.length > 0 && (
        <Rows>
          {found.slice(0, SHOWN).map(entry => (
            <Row key={entry.id}>
              <img src={avatarOf(entry.id)} alt="" />
              <div>
                <b>{entry.name}</b>
                {tab === "bans" && <small>{banText(entry)}</small>}
                {entry.level !== undefined && entry.level < 4 && <small>权限 {entry.level} 级（最高 4 级）</small>}
                <small>{entry.id}</small>
              </div>
              {remove(entry)}
            </Row>
          ))}
        </Rows>
      )}
      {found.length > SHOWN && <Lead><p>还有 {found.length - SHOWN} 人没有列出来，用搜索找。</p></Lead>}
      {ipBans.length > 0 && <>
        <Section>IP 封禁</Section>
        <Rows>
          {ipBans.slice(0, SHOWN).map(entry => (
            <Row key={entry.ip}>
              <div><b>{entry.ip}</b><small>{banText(entry)}</small></div>
              <Button type="button" $size="small" disabled={disabled} aria-label={`解除 ${entry.ip}`}
                onClick={() => void change({ list: "ipBans", add: false, ip: entry.ip },
                  { title: "已解除 IP 封禁", body: entry.ip })}>解除</Button>
            </Row>
          ))}
        </Rows>
      </>}
      {found.length === 0 && ipBans.length === 0 && (query
        ? <StateMessage icon="head" title="没有匹配的玩家" hint="可输入玩家名或 UUID 的一部分。" />
        : <StateMessage icon="head" title={EMPTY[tab].title} hint={EMPTY[tab].hint} />)}
      {banning !== null && <BanDialog name={banning} control={control}
        onClose={() => setBanning(null)} onDone={() => { setBanning(null); setName(""); }} />}
      {deop && <DeopDialog player={deop} control={control} onClose={() => setDeop(null)} />}
    </Scroll>
  );
}
