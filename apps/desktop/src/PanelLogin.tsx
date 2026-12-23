import { useState } from "react";
import { ThemeProvider } from "styled-components";
import { connect, login, type SignedOut } from "./api/panel";
import { Item } from "./art/Pix";
import { Button, Panel, TextInput } from "./components/ui";
import { useColorMode } from "./state/prefs";
import { GlobalStyle } from "./theme/GlobalStyle";
import { lightTheme, theme } from "./theme/theme";

interface PanelLoginProps {
  start: () => void;
  /** 登录后又失效了：到期、在别的设备上被退出、面板换了令牌。 */
  onExpired: (reason: SignedOut) => void;
  /** 为什么又回到登录页，或者为什么连不上。 */
  reason?: Error;
}

export function PanelLogin({ start, onExpired, reason }: PanelLoginProps) {
  const [mode] = useColorMode();
  const palette = mode === "light" ? lightTheme : theme;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(reason?.message ?? "");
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
              const form = new FormData(e.currentTarget);
              try {
                await login(form.get("token") as string, form.has("remember"));
                await connect(onExpired);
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
            <label style={{ display: "flex", alignItems: "center", gap: 8, cursor: "pointer" }}>
              <input type="checkbox" name="remember" style={{ width: 18, height: 18, margin: 0 }} />
              记住这台设备 30 天
            </label>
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
