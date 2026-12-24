import { useState } from "react";

import { connect, login, type SignedOut } from "./api/panel";
import { errorText, t } from "./i18n";

interface PanelLoginProps {
  start: () => void;
  /** 登录后又失效了：到期、在别的设备上被退出、面板换了令牌。 */
  onExpired: (reason: SignedOut) => void;
  /** 为什么又回到登录页，或者为什么连不上。 */
  reason?: Error;
}

/** 网页面板的登录。令牌换成 cookie 以后网页手里不留它。 / Signing in to the web panel. */
export function PanelLogin({ start, onExpired, reason }: PanelLoginProps) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(reason && errorText(reason));
  const submit = async (form: FormData) => {
    setBusy(true);
    try {
      await login(form.get("token") as string, form.has("remember"));
      await connect(onExpired);
      start();
    } catch (failure) {
      setError(errorText(failure));
      setBusy(false);
    }
  };
  return (
    <main>
      <h1>{t("Bamboo 服务器面板", "Bamboo server panel")}</h1>
      <form
        onSubmit={(event) => {
          event.preventDefault();
          void submit(new FormData(event.currentTarget));
        }}
      >
        <label htmlFor="token">{t("管理令牌", "Admin token")}</label>
        <input required autoFocus type="password" autoComplete="current-password" name="token" id="token" />
        <label>
          <input type="checkbox" name="remember" /> {t("记住这台设备 30 天", "Remember this device for 30 days")}
        </label>
        {error && <p role="alert">{error}</p>}
        <button type="submit" disabled={busy}>{busy ? t("正在连接", "Connecting") : t("进去", "Sign in")}</button>
      </form>
    </main>
  );
}
