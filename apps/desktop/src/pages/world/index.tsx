import { useEffect } from "react";
import styled from "styled-components";

import { go, useRoute } from "../../app/route";
import { errorText, t } from "../../i18n";
import { useWatch } from "../../state/live";
import { usePhase } from "../../state/server";
import { world } from "../../state/world";
import { Button, media, Notice, TabPanel, Tabs, Unseen, Window } from "../../ui";
import { Backups } from "./Backups";
import { MapView } from "./MapView";
import { Rules } from "./Rules";
import { Sky } from "./Sky";
import { ThisWorld } from "./ThisWorld";

/**
 * 世界和备份。地址：`#/world`、`#/world/rules`、`#/world/rules/<规则>`、`#/world/about`、`#/world/backups`；
 * 带上 `?dim=…&x=…&z=…` 地图就停在那一处。
 *
 * The world and its backups. With `?dim=…&x=…&z=…` the map opens at that spot.
 */
const Page = styled.div`
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
  grid-template-rows: auto minmax(0, 1fr);
  gap: 14px 24px;
  height: 100%;
  min-height: 460px;
  max-width: max(1240px, 78vw);
  margin: 0 auto;

  & > [data-wide] {
    grid-column: 1 / -1;
  }

  & > [data-map],
  & > [data-side] {
    grid-row: 2;
    min-width: 0;
    min-height: 0;
  }

  & > [data-map] {
    display: grid;
  }

  & > [data-side] {
    display: flex;
    flex-direction: column;
    margin-top: -6px;
  }

  ${media.narrow} {
    grid-template-columns: minmax(0, 1fr);
    grid-template-rows: none;
    height: auto;

    & > [data-map],
    & > [data-side] {
      grid-row: auto;
    }
  }
`;

const TABS = ["sky", "rules", "about", "backups"] as const;
type Tab = (typeof TABS)[number];

export default function WorldPage() {
  useWatch("players", "islands");
  const { rest: [asked, detail] } = useRoute();
  const tab: Tab = TABS.find((each) => each === asked) ?? "sky";
  const error = world.use((view) => view.error);
  const stopped = usePhase() === "stopped";
  // 存档坏了时先带人去备份那一栏，那里有办法。 / A broken save is fixed from the backups.
  const broken = Boolean(error) && stopped;
  useEffect(() => {
    if (broken && !asked) go("world", "backups");
  }, [broken, asked]);
  return (
    <Page>
      <Unseen><h1>{t("世界", "World")}</h1></Unseen>
      {broken && (
        <Notice data-wide="" tone="bad" action={tab !== "backups" && <Button size="small" icon="chest" onClick={() => go("world", "backups")}>{t("看有哪些备份", "See the backups")}</Button>}>
          {errorText(error)}
        </Notice>
      )}
      <div data-map="">
        <MapView />
      </div>
      <div data-side="">
        <Tabs
          id="world"
          label={t("世界的哪一样", "Part of the world")}
          value={tab}
          tabs={[
            { id: "sky", label: t("时间和天气", "Sky"), icon: "clock" },
            { id: "rules", label: t("规则", "Rules"), icon: "scroll" },
            { id: "about", label: t("这个世界", "This world"), icon: "grass" },
            { id: "backups", label: t("备份", "Backups"), icon: "chest" },
          ]}
          onChange={(to) => (to === "sky" ? go("world") : go("world", to))}
        />
        <TabPanel id="world" tab={tab}>
          <Window key={tab} fill>
            {tab === "sky" && <Sky />}
            {tab === "rules" && <Rules asked={detail} />}
            {tab === "about" && <ThisWorld />}
            {tab === "backups" && <Backups />}
          </Window>
        </TabPanel>
      </div>
    </Page>
  );
}
