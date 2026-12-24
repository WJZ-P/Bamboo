import { useEffect, useState } from "react";
import styled from "styled-components";

import { About } from "../components/world/About";
import { BackupList } from "../components/world/BackupList";
import { MapPanel } from "../components/world/MapPanel";
import { Closed, Stack } from "../components/world/parts";
import { Rules } from "../components/world/Rules";
import { DifficultyPick, Time, WeatherPick } from "../components/world/Sky";
import { Panel, PanelHeader, Segmented, StateMessage } from "../components/ui";
import { useWatch } from "../state/live";
import { useServer } from "../state/ServerContext";
import { errorText } from "../state/toastStore";
import { world } from "../state/world";
import { appear, enter } from "../theme/mixins";

const Page = styled.div`
  display: grid;
  flex: 1;
  grid-template-columns: minmax(0, 1fr) minmax(380px, 0.8fr);
  grid-template-rows: minmax(0, 1fr);
  gap: var(--gap);
  min-height: 0;

  @media (max-width: 1100px) {
    flex: none;
    grid-template-columns: minmax(0, 1fr);
    grid-template-rows: min(56dvh, 620px) auto;
  }
`;

const Map = styled(Panel)`${enter(0)}`;
const Side = styled(Panel)`${enter(1)}`;

const Tabs = styled.div`
  flex: none;
  margin-bottom: var(--gap);
`;

const Scroll = styled.div`
  flex: 1;
  min-height: 0;
  margin-right: -8px;
  padding-right: 8px;
  overflow-y: auto;
  ${appear}
`;

type Tab = "sky" | "rules" | "backups";
const TABS = [{ value: "sky", label: "时间天气" }, { value: "rules", label: "规则" }, { value: "backups", label: "备份" }] as const satisfies { value: Tab; label: string }[];

export function WorldPage() {
  useWatch("players", "islands");
  const { phase } = useServer();
  const error = world.use((view) => view.error);
  const info = world.use((view) => view.info);
  // 存档坏了时先带人去备份那一栏，那里有办法。 / A broken save is fixed from the backups.
  const broken = error !== null && phase === "stopped";
  const [tab, setTab] = useState<Tab>(broken ? "backups" : "sky");
  useEffect(() => { if (broken) setTab("backups"); }, [broken]);
  return (
    <Page>
      <Map><MapPanel /></Map>
      <Side>
        <PanelHeader title="世界" icon="grass" />
        <Tabs><Segmented<Tab> value={tab} options={TABS} label="世界的哪一样" onChange={setTab} /></Tabs>
        <Scroll key={tab}>
          {tab === "sky" && (error !== null ? <StateMessage icon="warning" title="世界读不出来" hint={errorText(error)} />
            : !info ? <p>正在读取…</p>
            : info.source === "none" ? <Stack><Closed /><StateMessage icon="grass" title="还没有世界" hint="开服时会生成一个，那以后就能在这里换时间、天气和难度。" /></Stack>
            : <Stack><Closed /><Time /><WeatherPick /><DifficultyPick /><About /></Stack>)}
          {tab === "rules" && <Rules />}
          {tab === "backups" && <Stack>
            {broken && <p role="alert">世界读不出来：{errorText(error)} 先别开服，从下面挑一份好的恢复。</p>}
            <BackupList />
          </Stack>}
        </Scroll>
      </Side>
    </Page>
  );
}
