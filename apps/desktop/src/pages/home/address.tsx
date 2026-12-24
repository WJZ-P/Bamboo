import { useState } from "react";
import styled from "styled-components";

import { openConnectHelp } from "../../api";
import { hrefTo } from "../../app/route";
import { useServerName } from "../../app/serverName";
import { t } from "../../i18n";
import { joinAddress, localAddress } from "../../lib/address";
import { CONNECT_HELP_URL } from "../../lib/links";
import { server } from "../../state/server";
import { settings } from "../../state/settings";
import { Button, copyText, Dialog, Facts, Icon, Link, media, toast, wellFace } from "../../ui";

export interface Addresses {
  /** 外地的朋友填的，服主自己写的。没写是空的。 */
  far: string;
  /** 同一个 Wi-Fi 里填的。 */
  near: string | null;
  /** 这台电脑自己。 */
  own: string;
  /** 只有这台电脑能连，别人连不进来。 */
  alone: boolean;
  /** 前面有代理：玩家直接连会被拒绝，要填代理的地址。 */
  proxied: boolean;
  /** 给朋友的那一个，没有能给的就是空的。 */
  give: string | null;
  port: number;
}

/** 该把哪个地址给朋友。正在用的优先，没开着就照设置里的。 / Which address to hand out. */
export function useAddresses(): Addresses | null {
  const saved = settings.use((view) => view.saved);
  const address = server.use((view) => view.snapshot?.address);
  const lan = server.use((view) => view.snapshot?.lanAddress);
  if (!saved) return null;
  const listener = address ?? joinAddress(saved.host, saved.port);
  const port = Number(listener.slice(listener.lastIndexOf(":") + 1));
  const host = listener.slice(0, listener.lastIndexOf(":")).replace(/^\[|\]$/g, "");
  const everywhere = host === "0.0.0.0" || host === "::";
  const alone = /^127\.|^::1$|^localhost$/i.test(host);
  const far = saved.publicAddress.trim();
  const near = lan ?? (everywhere || alone ? null : listener);
  const proxied = saved.forwarding !== "off";
  return { far, near, own: localAddress(listener), alone, proxied, give: far || (proxied || alone ? null : near), port };
}

const Place = styled.section`
  display: grid;
  gap: 4px;
  padding: 12px 14px 14px;
  background: rgb(255 255 255 / 0.4);

  & > div {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
  }

  & code {
    flex: 1 1 200px;
    min-width: 0;
    padding: 6px 12px;
    ${wellFace}
    background-color: #101010;
    color: #80ff20;
    font: 16px / 24px var(--mono);
    overflow-wrap: anywhere;
    user-select: text;
  }

  ${media.phone} {
    padding: 10px;
  }
`;

const copied = () => t("地址复制好了，发给朋友吧", "Address copied. Send it to your friends");

function Way({ title, address, children }: { title: string; address?: string | null; children: React.ReactNode }) {
  return (
    <Place aria-label={title}>
      <h3>{title}</h3>
      {address && (
        <div>
          <code>{address}</code>
          <Button size="small" icon="copy" onClick={() => void copyText(address, copied())}>{t("复制", "Copy")}</Button>
        </div>
      )}
      <p>{children}</p>
    </Place>
  );
}

/** 朋友怎么进来：分清他在哪，各填什么；进不来先查什么。 */
export function HowToJoin({ onClose }: { onClose: () => void }) {
  const addresses = useAddresses();
  const { host, gameVersion } = server.use((view) => view.snapshot) ?? {};
  const saved = settings.use((view) => view.saved);
  if (!addresses || !saved) return null;
  const { far, near, own, alone, proxied, port } = addresses;
  const edit = <Link href={hrefTo("settings", "basic", "publicAddress")} onClick={onClose}>{far ? t("改地址", "Change it") : t("把地址写下来", "Write the address down")}</Link>;
  return (
    <Dialog
      width={620}
      title={t("朋友怎么进来", "How friends join")}
      icon={<Icon name="sign" />}
      note={t(`打开 Minecraft Java 版 ${gameVersion}，点「多人游戏」→「添加服务器」，填地址。`, `In Minecraft Java Edition ${gameVersion}, choose Multiplayer, Add Server, and type in the address.`)}
      onClose={onClose}
      actions={
        <>
          {host?.openFolders
            ? <Button onClick={() => void openConnectHelp().catch(toast.bad)}>{t("还是进不来？一步步查", "Still stuck? Step by step")}</Button>
            : <Link tone="stone" href={CONNECT_HELP_URL} target="_blank" rel="noreferrer">{t("还是进不来？一步步查", "Still stuck? Step by step")}</Link>}
          <Button data-autofocus onClick={onClose}>{t("知道了", "All right")}</Button>
        </>
      }
    >
      {proxied ? (
        <Way title={t("从代理进来", "Through the proxy")} address={far}>
          {t("开着代理转发，直接连这台服务器会被拒绝，朋友要填代理的地址。", "Proxy forwarding is on, so connecting here directly is refused. Friends need the proxy's address.")} {edit}
        </Way>
      ) : (
        <>
          <Way title={t("和你在同一个 Wi-Fi 的", "On the same Wi-Fi")} address={near}>
            {alone
              ? <>{t("现在只让这台电脑自己连。要让别人进来，把监听地址改成 0.0.0.0，再重启。", "Only this computer may connect now. To let others in, set the listen address to 0.0.0.0 and restart.")} <Link href={hrefTo("settings", "network", "host")} onClick={onClose}>{t("去改", "Change it")}</Link></>
              : near ? t("连不上的话，多半是这台电脑的防火墙没放行。", "If it does not work, this computer's firewall is the usual reason.")
              : t("开服以后，要填的地址会写在这里。", "Once the server runs, the address appears here.")}
          </Way>
          <Way title={t("在外地的", "Somewhere else")} address={far}>
            {far
              ? edit
              : <>
                  {t(
                    `要先在路由器上把 TCP 端口 ${port} 转到这台电脑，朋友再填你家的公网 IP。路由器没有公网 IP 的，大家一起装 Tailscale、ZeroTier 这类组网软件最省事。`,
                    `Forward TCP port ${port} on your router to this computer; friends then use your public IP. Without a public IP, a network app such as Tailscale or ZeroTier for everyone is easiest.`,
                  )}{" "}
                  {edit}
                </>}
          </Way>
        </>
      )}
      <Facts
        items={[
          host?.kind === "app" && !proxied && [t("这台电脑自己进", "From this computer"), own],
          [t("白名单", "Whitelist"), saved.whiteList
            ? <Link key="list" href={hrefTo("players", "whitelist")} onClick={onClose}>{t("开着，先把朋友加进去", "On. Add your friends first")}</Link>
            : t("没开，知道地址的都能进", "Off. Anyone with the address can join")],
          [t("正版账号", "Paid account"), saved.onlineMode ? t("要有", "Needed") : t("不用", "Not needed")],
        ]}
      />
    </Dialog>
  );
}

/** 一整句邀请，粘给朋友就能照着做。 */
export function InviteButton({ address, size }: { address: string; size?: "small" }) {
  const version = server.use((view) => view.snapshot?.gameVersion);
  const name = useServerName();
  return (
    <Button
      size={size}
      icon="copy"
      onClick={() => void copyText(
        t(`来「${name}」玩：打开 Minecraft Java 版 ${version}，多人游戏 → 添加服务器，地址填 ${address}`, `Come and play on ${name}: in Minecraft Java Edition ${version}, choose Multiplayer, Add Server, and enter ${address}`),
        t("邀请复制好了，发给朋友吧", "Invitation copied. Send it to your friends"),
      )}
    >
      {t("复制邀请", "Copy an invitation")}
    </Button>
  );
}

export function HowToJoinButton() {
  const [open, setOpen] = useState(false);
  return (
    <>
      <Button tone="link" onClick={() => setOpen(true)}>{t("朋友怎么进来？", "How do friends join?")}</Button>
      {open && <HowToJoin onClose={() => setOpen(false)} />}
    </>
  );
}
