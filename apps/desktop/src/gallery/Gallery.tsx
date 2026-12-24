import { useState } from "react";
import styled, { ThemeProvider } from "styled-components";

import { type LanguageChoice, setLanguage, t, useLanguageChoice } from "../i18n";
import { theme } from "../theme/theme";
import { Choices, Lever, Link, media, Overlays, scroll, setSound, useSound } from "../ui";
import { WorldBackdrop } from "../world/WorldBackdrop";
import { Buttons, Fields, Picks, Switches } from "./Controls";
import { Halves } from "./Halves";
import { Inventory } from "./Inventory";
import { Floating } from "./Floating";
import { Bars, Charts, Folks, Goods, Signs, Tables, Words } from "./Things";

const Page = styled.main`
  position: fixed;
  inset: 0;
  padding: 18px clamp(12px, 4vw, 56px) 60px;
  ${scroll}

  & > header {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 10px 20px;
    max-width: 1240px;
    margin: 0 auto 14px;
  }

  & > header > h1 {
    flex: 1;
    min-width: 200px;
  }

  & > nav {
    display: flex;
    flex-wrap: wrap;
    gap: 6px 16px;
    max-width: 1240px;
    margin: 0 auto 18px;
  }

  & > div {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(360px, 100%), 1fr));
    align-items: start;
    gap: 14px;
    max-width: 1240px;
    margin: 0 auto;
  }

  ${media.phone} {
    padding: 12px 12px 40px;
  }
`;

const Shade = styled.div`
  position: fixed;
  inset: 0;
  background: rgb(8 10 16 / 0.45);
`;

/** 没有背景时截图每次都一样，冒烟测试用 `?plain`。 */
const plain = new URLSearchParams(location.search).has("plain");

/**
 * 部件样张：每个部件的每种样子，中英、宽窄都在这一页看。只在开发时有，`npx vite` 起来以后打开
 * `/gallery.html`；`scripts/ui/smoke.mjs` 也拿它跑冒烟测试。
 *
 * Every part in every state, in both languages and at any width. Development only.
 */
export function Gallery() {
  const language = useLanguageChoice();
  const sound = useSound();
  const [day, setDay] = useState(true);
  return (
    <>
      {!plain && (
        <ThemeProvider theme={theme}>
          <WorldBackdrop day={day ? 1 : 0} front={false} still={false} onStatic={() => {}} />
        </ThemeProvider>
      )}
      <Shade />
      <Page tabIndex={-1}>
        <header>
          <h1>{t("部件样张", "Parts")}</h1>
          <Choices<LanguageChoice>
            label={t("语言", "Language")}
            value={language}
            onChange={setLanguage}
            options={[
              { value: "system", label: t("跟随系统", "System") },
              { value: "zh", label: "中文" /* verbatim */ },
              { value: "en", label: "English" },
            ]}
          />
          <Lever on={sound} onChange={setSound}>
            {t("点击声", "Click sound")}
          </Lever>
          <Lever on={day} onChange={setDay}>
            {t("白天", "Daytime")}
          </Lever>
        </header>
        <nav aria-label={t("跳到", "Jump to")}>
          {[
            ["buttons", t("按钮", "Buttons")], ["switches", t("开关", "Switches")], ["fields", t("填东西", "Fields")],
            ["picks", t("选东西", "Choices")], ["goods", t("物品格", "Slots")], ["folks", t("玩家", "Players")],
            ["bars", t("血和进度", "Bars")], ["signs", t("告示牌和书", "Signs")], ["floating", t("浮在上面的", "Overlays")],
            ["words", t("标签和空的", "Tags")], ["charts", t("耗时图", "Charts")], ["tables", t("名单", "Lists")],
            ["halves", t("左右两栏", "Two columns")], ["inventory", t("背包", "Inventory")],
          ].map(([id, name]) => (
            <Link key={id} href={`#${id}`}>
              {name}
            </Link>
          ))}
        </nav>
        <div>
          <Buttons />
          <Switches />
          <Fields />
          <Picks />
          <Goods />
          <Folks />
          <Bars />
          <Signs />
          <Floating />
          <Words />
          <Charts />
          <Tables />
          <Halves />
          <Inventory />
        </div>
      </Page>
      <Overlays />
    </>
  );
}
