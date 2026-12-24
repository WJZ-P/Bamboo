import type { CSSProperties, RefObject } from "react";
import styled from "styled-components";

import { L, t } from "../../i18n";
import { players } from "../../state/players";
import { settings } from "../../state/settings";
import { Button, Icon, media, Ping, PopoverButton, pressed, Stack, tip } from "../../ui";

/** 游戏里的十六种颜色，`§` 后面跟的就是它们的序号。 / The sixteen colours behind `§`. */
const COLORS: Readonly<Record<string, string>> = {
  0: "#000000", 1: "#0000aa", 2: "#00aa00", 3: "#00aaaa", 4: "#aa0000", 5: "#aa00aa", 6: "#ffaa00", 7: "#aaaaaa",
  8: "#555555", 9: "#5555ff", a: "#55ff55", b: "#55ffff", c: "#ff5555", d: "#ff55ff", e: "#ffff55", f: "#ffffff",
};
const NAMES = {
  0: L("黑", "Black"), 1: L("深蓝", "Dark blue"), 2: L("深绿", "Dark green"), 3: L("青", "Dark aqua"), 4: L("深红", "Dark red"),
  5: L("紫", "Purple"), 6: L("金", "Gold"), 7: L("灰", "Gray"), 8: L("深灰", "Dark gray"), 9: L("蓝", "Blue"),
  a: L("绿", "Green"), b: L("天蓝", "Aqua"), c: L("红", "Red"), d: L("粉", "Pink"), e: L("黄", "Yellow"), f: L("白", "White"),
};
const STYLES: Readonly<Record<string, CSSProperties>> = {
  l: { textShadow: "2px 0 0 currentcolor" }, o: { fontStyle: "italic" }, n: { textDecoration: "underline" }, m: { textDecoration: "line-through" },
};

/** 按 `§` 拆成一段段带样子的字，最多两行，和游戏里一样。 */
function Formatted({ text }: { text: string }) {
  let color = "#808080";
  let style: CSSProperties = {};
  return text.split("\n").slice(0, 2).map((line, row) => {
    const [plain, ...parts] = line.split("§");
    const spans = [<span key="plain" style={{ color, ...style }}>{plain}</span>];
    parts.forEach((part, index) => {
      const code = part.charAt(0).toLowerCase();
      if (COLORS[code]) {
        color = COLORS[code];
        style = {};
      } else if (code === "r") {
        color = "#ffffff";
        style = {};
      } else if (STYLES[code]) style = { ...style, ...STYLES[code] };
      spans.push(<span key={index} style={{ color, ...style }}>{part.slice(1)}</span>);
    });
    return <p key={row}>{spans}&#8203;</p>;
  });
}

const Entry = styled.div`
  display: flex;
  gap: 14px;
  align-items: center;
  padding: 10px;
  border: 2px solid #ffffff;
  background: rgb(0 0 0 / 0.72);

  & > span:first-child {
    display: grid;
    flex: none;
    place-items: center;
    width: 64px;
    height: 64px;
    background: rgb(255 255 255 / 0.08);
  }

  & > div {
    flex: 1;
    min-width: 0;
  }

  & header {
    display: flex;
    gap: 10px;
    align-items: center;
  }

  & header > b {
    flex: 1;
    min-width: 0;
  }

  & p {
    overflow: hidden;
    white-space: pre;
  }

  ${media.phone} {
    gap: 10px;
    padding: 8px;
    & > span:first-child {
      width: 40px;
      height: 40px;
    }
  }
`;

/** 朋友在「多人游戏」里看到的那一条，边打边变。 / The entry in a friend's server list, as it is typed. */
export function ListEntry() {
  const motd = settings.useValue("motd") ?? "";
  const most = settings.useValue("maxPlayers") ?? 0;
  const count = players.use((view) => view.list.length);
  return (
    <Entry role="img" aria-label={t(`服务器列表里的样子：${motd.replace(/§./g, "")}`, `As seen in the server list: ${motd.replace(/§./g, "")}`)}>
      <span><Icon name="grass" /></span>
      <div aria-hidden>
        <header>
          <b>{t("Minecraft 服务器", "Minecraft Server")}</b>
          <span>{count}/{most}</span>
          <Ping ms={20} />
        </header>
        <Formatted text={motd} />
      </div>
    </Entry>
  );
}

const Swatches = styled.div`
  display: grid;
  grid-template-columns: repeat(8, minmax(0, 1fr));
  gap: 4px;

  & > button {
    height: 36px;
    border: 2px solid #000000;
    box-shadow: inset 2px 2px 0 rgb(255 255 255 / 0.35), inset -2px -2px 0 rgb(0 0 0 / 0.35);
  }

  ${media.mouse} {
    & > button:hover {
      border-color: #ffffff;
      transform: translateY(-2px);
    }
  }

  ${media.touch} {
    & > button {
      height: 44px;
    }
  }
`;

/** 给介绍上色：在光标那里放进 `§` 和颜色的序号，键盘上打不出这个符号。 */
export function MotdColors({ box }: { box: RefObject<HTMLElement | null> }) {
  const put = (code: string) => {
    const area = box.current?.querySelector("textarea");
    const text = settings.get().draft.motd ?? settings.get().saved?.motd ?? "";
    const from = area?.selectionStart ?? text.length;
    settings.edit("motd", `${text.slice(0, from)}§${code}${text.slice(area?.selectionEnd ?? from)}`);
    // 等新的字画上去，再把光标放到后面。 / Once the new text is in.
    requestAnimationFrame(() => area?.setSelectionRange(from + 2, from + 2));
  };
  return (
    <div>
      <PopoverButton
        size="small"
        align="start"
        panelLabel={t("给介绍上色", "Colour the description")}
        panel={() => (
          <Stack $gap={10}>
            <p>{t("从光标后面开始变色。", "Colours what follows the cursor.")}</p>
            <Swatches>
              {Object.entries(COLORS).map(([code, color]) => {
                const name = t(NAMES[code as unknown as keyof typeof NAMES]);
                return (
                  <button key={code} type="button" aria-label={name} style={{ background: color }} {...tip({ title: name, note: `§${code}` })} onClick={(event) => { pressed(event, "stone", { count: 5 }); put(code); }} />
                );
              })}
            </Swatches>
            <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
              <Button size="small" onClick={() => put("l")}>{t("粗", "Bold")}</Button>
              <Button size="small" onClick={() => put("o")}>{t("斜", "Italic")}</Button>
              <Button size="small" onClick={() => put("n")}>{t("下划线", "Underline")}</Button>
              <Button size="small" onClick={() => put("r")}>{t("变回平常", "Reset")}</Button>
            </div>
          </Stack>
        )}
      >
        {t("上色…", "Colours…")}
      </PopoverButton>
    </div>
  );
}
