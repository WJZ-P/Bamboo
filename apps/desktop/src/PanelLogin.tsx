import { useState } from "react";
import { ThemeProvider } from "styled-components";
import { connect } from "./api/panel";
import { Item } from "./art/Pix";
import { Button, Panel, TextInput } from "./components/ui";
import { useColorMode } from "./state/prefs";
import { GlobalStyle } from "./theme/GlobalStyle";
import { lightTheme, theme } from "./theme/theme";

interface PanelLoginProps {
  start: () => void;
  /** 登录后面板不再认这个令牌（比如换了令牌重启过）。 */
  onExpired: () => void;
  expired: boolean;
}

export function PanelLogin({ start, onExpired, expired }: PanelLoginProps) {
  const [mode] = useColorMode();
  const palette = mode === "light" ? lightTheme : theme;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(expired ? "原来的令牌已失效，请输入现在的令牌。" : "");
  return (
    <ThemeProvider theme={palette}>
      <GlobalStyle />
      <main
        style={{
          height: "100%",
          display: "grid",
          placeItems: "center",
          gridTemplateRows: "minmax(max-content, 1fr)",
          overflow: "auto",
          paddingBlock: 12,
          background: palette.light ? palette.color.void : "var(--tex-deepslate)",
          backgroundSize: 32,
        }}
      >
        <Panel style={{ width: "min(410px, 94vw)", padding: 24 }}>
          <h1 style={{ display: "flex", alignItems: "center", gap: 12, fontSize: 24, margin: "0 0 16px" }}>
            <Item name="bamboo" />
            Bamboo 服务器面板
          </h1>
          <form
            style={{ display: "grid", gap: 12 }}
            onSubmit={async (e) => {
              e.preventDefault();
              setBusy(true);
              try {
                await connect(new FormData(e.currentTarget).get("token") as string, onExpired);
                start();
              } catch (e) {
                setError(e instanceof Error ? e.message : "连接失败");
                setBusy(false);
              }
            }}
          >
            <label htmlFor="token">输入启动面板时设置的管理令牌</label>
            <TextInput
              required
              autoFocus
              type="password"
              autoComplete="current-password"
              name="token"
              id="token"
              placeholder="BAMBOO_PANEL_TOKEN"
            />
            {error && (
              <span role="alert" style={{ color: palette.color.red }}>
                {error}
              </span>
            )}
            <Button type="submit" $variant="bamboo" disabled={busy}>
              {busy ? "连接中…" : "连接服务器"}
            </Button>
          </form>
        </Panel>
      </main>
    </ThemeProvider>
  );
}
