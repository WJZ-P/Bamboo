import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import { setLanguage, useLanguage } from "../i18n";
import { installTextures, startTheme } from "../theme";
import { Gallery } from "./Gallery";

// 地址里定语言，截图和冒烟测试用：`gallery.html?lang=en#rows`。
const lang = new URLSearchParams(location.search).get("lang");
if (lang === "zh" || lang === "en" || lang === "system") setLanguage(lang);
startTheme();
installTextures();

/** 换语言时整页重建，和正式的页面一样。 */
function Root() {
  return <Gallery key={useLanguage()} />;
}

const root = document.getElementById("root");
if (root)
  createRoot(root).render(
    <StrictMode>
      <Root />
    </StrictMode>,
  );
