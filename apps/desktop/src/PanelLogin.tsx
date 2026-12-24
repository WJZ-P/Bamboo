import { useState } from "react";
import styled from "styled-components";

import { connect, login, type SignedOut } from "./api/panel";
import { wordmark } from "./art/wordmark";
import { errorText, t, useLanguage } from "./i18n";
import { Button, Field, Input, Overlays, Stack, Tick, Window } from "./ui";
import { WorldBackdrop } from "./world/WorldBackdrop";

interface PanelLoginProps {
  start: () => void;
  /** 登录后又失效了：到期、在别的设备上被退出、面板换了令牌。 */
  onExpired: (reason: SignedOut) => void;
  /** 为什么又回到登录页，或者为什么连不上。 */
  reason?: Error;
}

const Middle = styled.main`
  position: relative;
  display: grid;
  align-content: safe center;
  justify-items: center;
  gap: 24px;
  height: 100%;
  padding: 24px 12px;
  overflow: auto;

  & > img {
    max-width: 78vw;
    height: auto;
  }

  & > section {
    width: min(440px, 100%);
  }
`;

const nothing = () => {};

/** 网页面板的登录。令牌换成 cookie 以后网页手里不留它。 / Signing in to the web panel. */
export function PanelLogin({ start, onExpired, reason }: PanelLoginProps) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(reason && errorText(reason));
  const [token, setToken] = useState("");
  const [remember, setRemember] = useState(false);
  const [mark] = useState(wordmark);
  const submit = async () => {
    if (busy) return;
    if (!token) return setError(t("先填令牌。", "Enter the token first."));
    setBusy(true);
    try {
      await login(token, remember);
      await connect(onExpired);
      start();
    } catch (failure) {
      setError(errorText(failure));
      setBusy(false);
    }
  };
  return (
    <>
      <WorldBackdrop day={0} front={false} still={false} onStatic={nothing} />
      <Middle key={useLanguage()} tabIndex={-1}>
        <img src={mark.url} width={mark.width * 2} height={mark.height * 2} alt="Bamboo" />
        <Window look="chest" title={t("服务器面板", "Server panel")}>
          <form noValidate onSubmit={(event) => { event.preventDefault(); void submit(); }}>
            <Stack>
              <Field
                label={t("管理令牌", "Admin token")}
                note={t("就是启动面板时设的 BAMBOO_PANEL_TOKEN。", "The BAMBOO_PANEL_TOKEN the panel was started with.")}
                error={error}
              >
                <Input type="password" name="token" autoComplete="current-password" autoFocus value={token} onChange={(text) => { setToken(text); setError(undefined); }} />
              </Field>
              <Tick on={remember} onChange={setRemember}>{t("记住这台设备 30 天", "Remember this device for 30 days")}</Tick>
              <Button type="submit" tone="bamboo" wide busy={busy}>{t("进去", "Sign in")}</Button>
            </Stack>
          </form>
        </Window>
      </Middle>
      <Overlays />
    </>
  );
}
