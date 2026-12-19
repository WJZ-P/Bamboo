import { useState } from "react";
import { ThemeProvider } from "styled-components";
import { connect } from "./api/panel";
import { Item } from "./art/Pix";
import { Button, Panel } from "./components/ui";
import { useColorMode } from "./state/prefs";
import { GlobalStyle } from "./theme/GlobalStyle";
import { lightTheme, theme } from "./theme/theme";

export function PanelLogin({ start, lost = false }: { start: () => void; lost?: boolean }) {
  const [mode] = useColorMode();
  const palette = mode === "light" ? lightTheme : theme;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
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
          {lost ? (
            <>
              <p role="alert">与面板的连接已断开。请重新连接以获取最新状态。</p>
              <Button type="button" onClick={() => location.reload()}>
                重新连接
              </Button>
            </>
          ) : (
            <form
              style={{ display: "grid", gap: 12 }}
              onSubmit={async (e) => {
                e.preventDefault();
                setBusy(true);
                try {
                  await connect(new FormData(e.currentTarget).get("token") as string, () =>
                    window.dispatchEvent(new Event("panel-disconnected")),
                  );
                  start();
                } catch (e) {
                  setError(e instanceof Error ? e.message : "连接失败");
                  setBusy(false);
                }
              }}
            >
              <label htmlFor="token">输入启动面板时设置的管理令牌</label>
              <input
                style={{
                  background: palette.color.field,
                  color: palette.color.text,
                  padding: 10,
                  border: "2px solid " + palette.color.fieldBorder,
                  minWidth: 0,
                }}
                required
                autoFocus
                type="password"
                autoComplete="off"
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
          )}
        </Panel>
      </main>
    </ThemeProvider>
  );
}
