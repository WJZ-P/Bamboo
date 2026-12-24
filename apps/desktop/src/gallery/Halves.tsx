import { useState } from "react";
import styled from "styled-components";

import { t } from "../i18n";
import { type Column, Empty, Facts, Head, Hearts, media, Ping, Rows, SearchInput, Split, TabPanel, Tabs, Window } from "../ui";
import { PEOPLE, type Person } from "./data";

const High = styled.div`
  height: 480px;

  ${media.narrow} {
    height: auto;
  }
`;

const Tall = styled.div`
  height: 300px;
`;

const COLUMNS: readonly Column<Person>[] = [
  { id: "name", title: "", cell: (person) => <>{person.name}<Hearts value={person.hp} /></> },
  { id: "ping", title: "", width: "28px", align: "end", phone: "end", cell: (person) => <Ping ms={person.ping} /> },
];
const byId = (person: Person) => person.id;
const face = (person: Person) => <Head id={person.id} />;

/** 左右两栏的一整页：标签、窗口、名单、详情。手机上点开的那个人换掉名单。 */
export function Halves() {
  const [tab, setTab] = useState<"on" | "banned">("on");
  const [find, setFind] = useState("");
  const [chosen, setChosen] = useState<Person | null>(null);
  const list = PEOPLE.slice(0, 30).filter(({ name }) => name.toLowerCase().includes(find.toLowerCase()));
  return (
    <High id="halves" style={{ gridColumn: "1 / -1" }}>
      <Split
        sideLabel={t("这个人", "This player")} onBack={() => setChosen(null)} open={chosen !== null} backLabel={t("所有人", "Everyone")}
        side={
          <Window look="chest" title={chosen?.name ?? t("没选人", "Nobody chosen")}>
            {chosen ? (
              <Facts items={[[t("在哪", "Where"), chosen.place()], [t("血量", "Health"), <Hearts key="hp" value={chosen.hp} />]]} />
            ) : (
              <Empty title={t("点左边一个人看看", "Pick someone on the left")} />
            )}
          </Window>
        }
      >
        <Tabs
          id="halves-tabs" label={t("看哪些人", "Which players")} value={tab} onChange={setTab}
          tabs={[{ id: "on", label: t("在线", "Online"), icon: "head", count: 30 }, { id: "banned", label: t("封禁", "Banned"), icon: "barrier" }]}
        />
        <TabPanel id="halves-tabs" tab={tab}>
          <Window fill label={t("名单", "List")}>
            <SearchInput label={t("找名字", "Find a name")} value={find} onChange={setFind} style={{ marginBottom: 12 }} />
            <Tall>
              <Rows
                label={t("在线的人", "Players online")} items={tab === "on" ? list : []} id={byId} columns={COLUMNS} lead={face} selected={chosen?.id ?? null}
                onOpen={setChosen} empty={<Empty icon="barrier" title={t("一个都没有", "Nobody")} />}
              />
            </Tall>
          </Window>
        </TabPanel>
      </Split>
    </High>
  );
}
