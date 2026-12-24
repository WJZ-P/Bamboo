import { type ReactNode, useId, useState } from "react";
import styled from "styled-components";

import type { PluginsView, PluginView } from "../../api";
import { linkTo } from "../../app/route";
import { formatNumber, t } from "../../i18n";
import { pluginResults } from "../../lib/plugins";
import { Button, Dim, Empty, Icon, media, nudge, onDark, pressed, Tag, tip, wellFace, Window } from "../../ui";
import { flip } from "./flip";
import { troubleLine } from "./trouble";
import { costText, faceOf, HEAVY_MS, inTrouble, inUse, nameOf, pendingText } from "./words";

const Pair = styled.div`
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
  gap: 20px;
  min-height: 0;

  ${media.narrow} {
    grid-template-columns: minmax(0, 1fr);
  }
`;

const List = styled.ul`
  display: grid;
  gap: 4px;
`;

const Pack = styled.li`
  position: relative;
  display: flex;
  align-items: center;
  gap: 14px;
  min-height: 84px;
  padding: 6px 10px 6px 6px;
  border: 2px solid transparent;

  ${media.mouse} {
    &:hover {
      border-color: var(--edge);
      background: rgb(255 255 255 / 0.1);
    }
  }

  & > div {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }

  & > div > p {
    display: -webkit-box;
    overflow: hidden;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
  }

  & > div > p[data-bad] {
    color: var(--bad);
  }
`;

/* 整行都点得开，图标和「配置」在它上面。 / The whole row opens it; the icon and button sit above. */
const Open = styled.a`
  position: absolute;
  inset: 0;

  &:focus-visible {
    outline-offset: -2px;
  }
`;

const Face = styled.button`
  position: relative;
  z-index: 1;
  display: grid;
  flex: none;
  place-items: center;
  width: 68px;
  height: 68px;
  ${wellFace}

  &[data-off] > svg:first-child {
    filter: grayscale(0.8) brightness(0.75);
  }

  & > span {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    background: rgb(0 0 0 / 0.55);
    opacity: 0;
    transition: opacity 120ms;
  }

  ${media.mouse} {
    &:hover > span {
      opacity: 1;
    }
    &:hover > svg:first-child {
      animation: ${nudge} 300ms var(--back);
    }
  }

  &:focus-visible > span {
    opacity: 1;
  }

  &:active {
    transform: translateY(2px);
  }

  &[aria-disabled="true"] {
    filter: brightness(0.7);
  }
`;

const Above = styled.div`
  position: relative;
  z-index: 1;
  flex: none !important;

  /* 窄的时候点整行进去，配置就在里面。 / On a phone the row itself leads there. */
  ${media.phone} {
    display: none;
  }
`;

const PAGE = 60;

/** 换了栏以后，焦点跟着它过去。 / Focus follows the plugin to its new column. */
const follow = (file: string) =>
  requestAnimationFrame(() => {
    if (document.activeElement && document.activeElement !== document.body) return;
    document.querySelector<HTMLElement>(`[data-flip="${CSS.escape(file)}"]`)?.focus({ preventScroll: true });
  });

function Row({ plugin, all }: { plugin: PluginView; all: PluginView[] }) {
  const id = useId();
  const [busy, setBusy] = useState(false);
  const used = inUse(plugin);
  const bad = inTrouble(plugin);
  const waiting = pendingText(plugin);
  const name = nameOf(plugin);
  const line = troubleLine(plugin, all);
  const heavy = plugin.msPerTick >= HEAVY_MS;
  // 没装上的扳不动，点开看怎么办；正要删的也是。 / A broken one has nothing to flip; open it instead.
  const flips = !(plugin.state === "skipped" && bad) && plugin.pending !== "remove" && plugin.pending !== "install";
  const face = <Icon name={bad && !used ? "barrier" : faceOf(plugin.id || plugin.file)} dots={1.5} />;
  return (
    <Pack>
      {flips ? (
        <Face
          type="button"
          data-flip={plugin.file}
          data-off={used ? undefined : ""}
          aria-disabled={busy || undefined}
          aria-label={used ? t(`停用 ${name}`, `Turn off ${name}`) : t(`启用 ${name}`, `Turn on ${name}`)}
          {...tip(used ? t("停用", "Turn off") : t("启用", "Turn on"))}
          onClick={async (event) => {
            if (busy) return;
            pressed(event, used ? "stone" : "xp", { pitch: used ? 0.8 : 1.2 });
            setBusy(true);
            const done = await flip(plugin, !used);
            setBusy(false);
            if (done) follow(plugin.file);
          }}
        >
          {face}
          <span><Icon name={used ? "pause" : "play"} dots={2} /></span>
        </Face>
      ) : (
        <Face as="span" data-off={bad ? undefined : ""}>{face}</Face>
      )}
      <Open {...linkTo("plugins", plugin.file)} aria-labelledby={id} />
      <div>
        <span id={id}>{name}</span>{" "}
        {plugin.version && <Dim>{plugin.version}</Dim>}{" "}
        {waiting && <Tag tone="wait">{waiting}</Tag>}{" "}
        {heavy && <Tag tone="bad">{costText(plugin.msPerTick)}</Tag>}
        {plugin.description && !(bad && !used) && <p><Dim>{plugin.description}</Dim></p>}
        {line && <p data-bad="">{line}</p>}
      </div>
      {used && plugin.pending !== "install" && (
        <Above>
          <Button size="small" aria-label={t(`${name} 的配置`, `Settings of ${name}`)} onClick={linkTo("plugins", plugin.file, "files").onClick}>{t("配置", "Settings")}</Button>
        </Above>
      )}
    </Pack>
  );
}

function Column({ title, list, all, empty, children }: { title: string; list: PluginView[]; all: PluginView[]; empty: ReactNode; children?: ReactNode }) {
  const [shown, setShown] = useState(PAGE);
  return (
    <Window fill title={title} aside={list.length > 0 && <Dim>{formatNumber(list.length)}</Dim>}>
      {list.length ? <List>{list.slice(0, shown).map((plugin) => <Row key={plugin.file} plugin={plugin} all={all} />)}</List> : empty}
      {list.length > shown && <Button wide onClick={() => setShown(shown + PAGE)}>{t(`再看 ${Math.min(PAGE, list.length - shown)} 个`, `Show ${Math.min(PAGE, list.length - shown)} more`)}</Button>}
      {children}
    </Window>
  );
}

const Strays = styled.ul`
  display: grid;
  gap: 10px;
  margin-top: 8px;
  overflow-wrap: anywhere;

  & > li {
    padding: 8px 10px;
    background: rgb(0 0 0 / 0.34);
  }
`;

const Heading = styled.h3`
  margin-top: 18px;
  ${onDark}
  color: var(--gold);
`;

const strayText = (why: PluginsView["strays"][number]["why"]) => ({
  bukkit: () => t("Bukkit、Paper 的插件，这里用不了。Bamboo 有自己的插件，这个文件可以删了。", "A Bukkit or Paper plugin, which does not work here. Bamboo has plugins of its own; this file can go."),
  library: () => t("只有一个库，没有 plugin.toml。去作者那里下载完整的 zip。", "Only a library, with no plugin.toml. Download the full zip from its author."),
  folder: () => t("多套了一层文件夹。把里面有 plugin.toml 的那个文件夹挪出来。", "Wrapped in an extra folder. Move out the folder inside that has plugin.toml."),
  component: () => t("这是组件，要放进 plugins/wasm_host/plugins/，由 wasm_host 插件来跑。", "This is a component. It belongs in plugins/wasm_host/plugins/, where the wasm_host plugin runs it."),
})[why]();

const byName = (a: PluginView, b: PluginView) => Number(inTrouble(b)) - Number(inTrouble(a)) || nameOf(a).localeCompare(nameOf(b));

/** 选资源包那样两栏：左边没在用的，右边用着的，点图标就过去。 / Two columns, like choosing resource packs. */
export function Shelf({ view, search, onChoose }: { view: PluginsView; search: string; onChoose: () => void }) {
  const { visible } = pluginResults(view.plugins, search, "all");
  const used = visible.filter(inUse).sort(byName);
  const idle = visible.filter((plugin) => !inUse(plugin)).sort(byName);
  const none = (text: string) => <Empty title={search ? t("没有对得上的", "Nothing matches") : text} />;
  return (
    <Pair>
      <Column title={t("没在用的", "Not in use")} list={idle} all={view.plugins} empty={none(t("没有停用的，也没有装不上的", "None turned off, none broken"))}>
        {view.strays.length > 0 && !search && (
          <>
            <Heading>{t("放错地方的文件", "Files that do not belong")}</Heading>
            <Strays>{view.strays.map(({ file, why }) => <li key={file}>{file}<br /><Dim>{strayText(why)}</Dim></li>)}</Strays>
          </>
        )}
      </Column>
      <Column
        title={t("用着的", "In use")}
        list={used}
        all={view.plugins}
        empty={view.plugins.length || search ? none(t("一个都没启用", "None is turned on")) : (
          <Empty icon="plugin" title={t("还没装插件", "No plugins yet")} note={t("插件能加命令、领地、商店这些。没有它们服务器也照样玩。", "Plugins add commands, land claims, shops and more. The server plays fine without any.")}>
            <Button size="small" icon="plus" onClick={onChoose}>{t("装一个", "Install one")}</Button>
          </Empty>
        )}
      />
    </Pair>
  );
}
