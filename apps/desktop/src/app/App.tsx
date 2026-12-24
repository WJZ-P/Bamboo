import { ThemeProvider } from "styled-components";

import { t, useLanguage } from "../i18n";
import { GlobalStyle } from "../theme/GlobalStyle";
import { theme } from "../theme/theme";
import { VIEWS } from "./pages";
import { linkTo, PAGES, usePage } from "./route";

export function App() {
  const page = usePage();
  const View = VIEWS[page];
  return (
    <ThemeProvider theme={theme}>
      <GlobalStyle />
      {/* 换语言就整页重建；没填完的都在 store 里。 / Changing the language rebuilds the page. */}
      <div key={useLanguage()} style={{ height: "100%", display: "grid", gridTemplateRows: "auto minmax(0, 1fr)" }}>
        <nav aria-label={t("页面", "Pages")}>
          {PAGES.map((each) => (
            <a key={each} {...linkTo(each)} aria-current={each === page ? "page" : undefined} style={{ padding: 12 }}>
              {each}
            </a>
          ))}
        </nav>
        <main tabIndex={-1} style={{ overflow: "auto", padding: 16 }}>
          <View key={page} />
        </main>
      </div>
    </ThemeProvider>
  );
}
