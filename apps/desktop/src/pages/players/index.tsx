import { useCallback, useEffect, useRef, useState } from "react";
import styled from "styled-components";

import { go, replace, useRoute } from "../../app/route";
import { formatNumber, t } from "../../i18n";
import { rosters } from "../../state/lists";
import { useWatch } from "../../state/live";
import { players } from "../../state/players";
import { usePhase } from "../../state/server";
import { usePhone } from "../../theme";
import { Button, Empty, media, type RowsHandle, Split, type TabItem, TabPanel, Tabs, Unseen, Window } from "../../ui";
import { crew, endCrew } from "./crew";
import { CrewPanel } from "./CrewPanel";
import { type Doing, DoingDialog } from "./dialogs";
import { KnownList, OnlineList, RosterList, type RosterName } from "./lists";
import { PersonPanel } from "./Person";
import { ReportNote } from "./Report";

/**
 * 玩家。左边五张名单，右边是点开的那个人的背包界面；选着几个人时，右边是能一起对他们做的事。
 *
 * 地址：`#/players/<uuid>` 是打开着的人，`?list=known|whitelist|bans|operators` 是哪张名单。没写名单时开着服
 * 看在线的，停着看来过的。
 *
 * Players: five lists on the left, and the inventory screen of whoever is open on the right, or what to do
 * with everyone picked. `#/players/<uuid>?list=…` holds both.
 */
const LISTS = ["online", "known", "whitelist", "bans", "operators"] as const;
type ListName = (typeof LISTS)[number];

/* 平板也放得下左右两栏；两边都占满高度，名单自己滚，页面不滚。手机上点开的人照旧接着页面滚。 */
const Both = styled(Split)`
  && {
    height: 100%;
    min-height: 420px;
  }

  @media (min-width: 768px) and (max-width: 1099px) {
    && {
      grid-template-columns: minmax(0, 1fr) 440px;
      gap: 12px;
    }

    && > [data-side] {
      margin: -8px -12px -12px -8px;
      padding: 8px 12px 12px 8px;
      overflow-y: auto;
    }
  }

  ${media.phone} {
    &&[data-open] {
      height: auto;
    }
  }
`;

export default function PlayersPage() {
  useWatch("players", "islands");
  const { rest: [open = null], query: { list: asked } } = useRoute();
  const phase = usePhase();
  const phone = usePhone();
  const lists = rosters.useAnswer().value;
  const online = players.use((view) => view.list.length);
  const choosing = crew.use((view) => view.on);
  const count = crew.use((view) => view.picked.size);
  const [query, setQuery] = useState("");
  const [doing, setDoing] = useState<Doing | null>(null);
  /** 手机上：看选上的几个人。 */
  const [crewOpen, setCrewOpen] = useState(false);
  const table = useRef<RowsHandle>(null);

  const list: ListName = LISTS.find((each) => each === asked) ?? (phase === "stopped" ? "known" : "online");
  const first = useFirst(!phone && list === "online" && !choosing);
  const shown = open ?? first;
  const where = asked ? [{ list: asked }] : [];

  const show = useCallback(
    (uuid: string) => {
      const at = asked ? [{ list: asked }] : [];
      // 手机上是翻到另一页，后退要能回来；旁边就有的换人不留脚印。 / Only phones change pages here.
      if (phone) go("players", uuid, ...at);
      else replace("players", uuid, ...at);
    },
    [phone, asked],
  );
  const turn = (next: ListName) => {
    if (choosing && (next !== "online" && next !== "known")) endCrew();
    replace("players", ...(shown && !phone ? [shown] : []), { list: next });
  };
  const back = () => {
    if (crewOpen) setCrewOpen(false);
    else replace("players", ...where);
  };
  // 不选人了、一个都没选，就没有那一页。 / Nobody picked, nothing to show.
  useEffect(() => {
    if (!count) setCrewOpen(false);
  }, [count]);
  // 离开这一页就不选了：回来时早忘了选过谁。 / Leaving the page drops the selection.
  useEffect(() => endCrew, []);

  const tabs: TabItem<ListName>[] = [
    { id: "online", label: t("在线", "Online"), icon: "head", count: phase === "running" ? online : undefined },
    { id: "known", label: t("来过的", "Past"), icon: "clock" },
    { id: "whitelist", label: t("白名单", "Whitelist"), icon: "shield", count: lists?.whitelist.length },
    { id: "bans", label: t("封禁", "Banned"), icon: "barrier", count: lists ? lists.bans.length + lists.ipBans.length : undefined },
    { id: "operators", label: t("管理员", "Operators"), icon: "crown", count: lists?.operators.length },
  ];
  const props = { query, onQuery: setQuery, open: shown, onOpen: show, onDo: setDoing, onKnown: () => turn("known"), table };
  return (
    <>
      <Unseen as="h1">{t("玩家", "Players")}</Unseen>
      <Both
        onBack={back}
        open={choosing ? crewOpen : open !== null}
        backLabel={t("所有人", "Everyone")}
        sideLabel={choosing ? t("选上的人", "Players picked") : t("点开的人", "The player opened")}
        side={
          choosing ? <CrewPanel onDo={setDoing} />
          : shown ? <PersonPanel key={shown} uuid={shown} onDo={setDoing} />
          : (
            <Window look="chest">
              <Empty icon="head" title={t("点一个人看看", "Pick someone")} note={t("他的背包、去过哪，和能对他做的事都在这里。", "Their inventory, their record and what you can do show up here.")} />
            </Window>
          )
        }
      >
        <ReportNote />
        <Tabs id="who" label={t("看哪些人", "Which players")} value={list} tabs={tabs} onChange={turn} />
        <TabPanel id="who" tab={list}>
          {list === "online" ? <OnlineList {...props} /> : list === "known" ? <KnownList {...props} />
            : <RosterList key={list} list={list as RosterName} {...props} />}
        </TabPanel>
        {choosing && (
          <Chosen role="status">
            <span>{count ? t(`选了 ${formatNumber(count)} 个人`, `${formatNumber(count)} picked`) : t("点名单里的人选上他们", "Press players to pick them")}</span>
            {phone && <Button tone="bamboo" disabled={!count} onClick={() => setCrewOpen(true)}>{t("对他们做…", "What to do…")}</Button>}
          </Chosen>
        )}
      </Both>
      <DoingDialog doing={doing} onClose={() => setDoing(null)} />
    </>
  );
}

const Chosen = styled.div`
  display: flex;
  flex: none;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 8px 14px;
  min-height: 44px;
  padding-top: 10px;
`;

/**
 * 没点谁的时候右边先放在线的第一个。放上了就不自己换：他走了右边还是他，不然正要按「踢」时底下的人会变。
 *
 * With nobody opened the first one online is shown, and stays even after leaving: the panel must never
 * change hands under someone about to press Kick.
 */
function useFirst(wanted: boolean) {
  const first = players.use((view) => view.list[0]?.uuid ?? null);
  const [kept, setKept] = useState<string | null>(null);
  useEffect(() => {
    if (wanted && first && !kept) setKept(first);
  }, [wanted, first, kept]);
  return wanted ? (kept ?? first) : null;
}
