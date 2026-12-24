import { useEffect, useState } from "react";

import { type Device, listDevices } from "../api/panel";
import { errorText, formatAgo, t } from "../i18n";
import { Button, Dim, Icon, Line, Link, PopoverButton, Skeleton, Stack, Tag } from "../ui";
import { leavePanel } from "./leave";
import { hrefTo } from "./route";

const deviceName = ({ browser, os }: Device) =>
  [browser, os].filter(Boolean).join(" · ") || t("认不出的设备", "Unknown device");

/** 谁登录着这个面板。只看，把哪台请出去在设置页。 / Who is signed in. Settings can sign them out. */
function Devices({ close }: { close: () => void }) {
  const [devices, setDevices] = useState<Device[] | null>(null);
  const [error, setError] = useState<unknown>();
  useEffect(() => {
    let gone = false;
    listDevices().then((list) => !gone && setDevices(list), (reason) => !gone && setError(reason));
    return () => {
      gone = true;
    };
  }, []);
  return (
    <Stack>
      <h3>{t("谁登录着面板", "Signed in to the panel")}</h3>
      {error ? <p role="alert">{errorText(error)}</p> : !devices ? <Skeleton rows={2} /> : (
        <ul>
          {devices.slice(0, 6).map((device) => (
            <li key={device.id}>
              <Line>
                <span>{deviceName(device)}</span>
                {device.current ? <Tag tone="good">{t("就是这里", "This one")}</Tag> : <Dim>{formatAgo(device.seenAtMs)}</Dim>}
              </Line>
            </li>
          ))}
        </ul>
      )}
      <Line>
        <Link tone="stone" size="small" href={hrefTo("settings", "panel")} onClick={close}>{t("管理设备", "Manage devices")}</Link>
        <Button size="small" icon="power" onClick={() => { close(); leavePanel(); }}>{t("退出面板", "Sign out")}</Button>
      </Line>
    </Stack>
  );
}

export function UsersButton() {
  return (
    <PopoverButton size="small" aria-label={t("谁登录着面板", "Who is signed in")} hint={t("谁登录着面板", "Who is signed in")} panel={(close) => <Devices close={close} />}>
      <Icon name="head" dots={0.5} />
    </PopoverButton>
  );
}
