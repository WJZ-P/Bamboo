import { useEffect, useState } from "react";
import styled from "styled-components";

import { openServerDir } from "../../api";
import { type Device, forgetDevice, listDevices, logout } from "../../api/panel";
import { errorText, type LanguageChoice, setLanguage, t, useLanguageChoice } from "../../i18n";
import { usePref } from "../../state/prefs";
import { server } from "../../state/server";
import { settings } from "../../state/settings";
import { useMedia } from "../../theme";
import { Ago, ask, Block, Button, Choices, copyText, Dim, Empty, Facts, Field, Lever, Line, media, setMotion, setSound, Skeleton, Stack, Tag, toast, useMotion, useSound, When, Window } from "../../ui";

/* 语言自己的名字不翻译，看不懂现在这种的人也找得到。 */
const LANGUAGES: readonly { value: LanguageChoice; label: string }[] = [
  { value: "zh", label: "中文" }, // verbatim
  { value: "en", label: "English" },
];

function Look() {
  const language = useLanguageChoice();
  const sound = useSound();
  const motion = useMotion();
  const reduced = useMedia("(prefers-reduced-motion: reduce)");
  const [backdrop, setBackdrop] = usePref("bamboo.backdrop", ["live", "still"] as const);
  return (
    <Stack $gap={18}>
      <Field label={t("语言", "Language")}>
        <Choices value={language} options={[{ value: "system", label: t("跟着系统", "Same as the system") }, ...LANGUAGES]} onChange={setLanguage} />
      </Field>
      <Lever on={sound} onChange={setSound} note={t("按按钮时响一声。", "A click when you press things.")}>{t("点击声", "Click sounds")}</Lever>
      <Lever
        on={motion && !reduced}
        disabled={reduced}
        onChange={setMotion}
        note={reduced
          ? t("系统设了减少动态效果，这里跟着它。", "Your system asks for reduced motion, and this follows it.")
          : t("按钮弹起、碎屑、窗口冒出来这些。", "Springing buttons, flying chips and opening windows.")}
      >
        {t("动效", "Motion")}
      </Lever>
      <Lever on={backdrop === "live" && !reduced} disabled={reduced} onChange={(on) => setBackdrop(on ? "live" : "still")} note={t("关了省一点显卡。", "Turning it off saves some graphics power.")}>
        {t("背景里的世界会动", "Moving world in the background")}
      </Lever>
    </Stack>
  );
}

const deviceName = ({ browser, os }: Device) => [browser, os].filter(Boolean).join(" · ") || t("认不出的设备", "Unknown device");

const List = styled.ul`
  display: grid;
  gap: 4px;

  & > li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px 14px;
    padding: 10px 12px;
    background: rgb(0 0 0 / 0.34);
  }

  & > li > div {
    flex: 1 1 240px;
    min-width: 0;
  }

  & p {
    color: var(--dim);
  }

  ${media.phone} {
    & > li {
      padding: 10px;
    }
  }
`;

/** 退出这个浏览器。没保存的改动也一起清掉，不留给下一个用这台电脑的人。 */
function signOut() {
  const unsaved = Object.keys(settings.get().draft).length;
  void ask({
    title: t("退出面板？", "Sign out?"),
    note: [
      unsaved > 0 && t(`还有 ${unsaved} 项设置没保存，退出就没了。`, `${unsaved} unsaved settings will be lost.`),
      t("服务器接着开。下次进来要再输一次令牌。", "The server keeps running. Coming back needs the token."),
    ].filter(Boolean).join(" "),
    confirm: t("退出", "Sign out"),
    async run() {
      await logout();
      settings.discard();
      window.location.reload();
    },
  });
}

/** 网页面板登录着哪些设备。 / The devices signed in to the web panel. */
function Devices() {
  const [devices, setDevices] = useState<Device[] | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const read = (work: Promise<Device[]>) => work.then((list) => { setDevices(list); setError(null); }, setError);
  useEffect(() => void read(listDevices()), []);
  const forget = async (id: string | null, said: string) => {
    setBusy(id ?? "all");
    try {
      setDevices(await forgetDevice(id));
      toast({ title: said, text: t("那边马上要重新输令牌", "It needs the token again right away"), icon: "shield" });
    } catch (reason) {
      toast.bad({ title: t("没退出成", "Could not sign it out"), text: errorText(reason) });
    } finally {
      setBusy(null);
    }
  };
  const others = devices?.filter((device) => !device.current).length ?? 0;
  return (
    <Block
      title={t("谁登录着这个面板", "Signed in to this panel")}
      aside={others > 1 && (
        <Button size="small" busy={busy === "all"} onClick={() => void forget(null, t("别的都退出了", "All others are signed out"))}>
          {t("别的都退出", "Sign out all others")}
        </Button>
      )}
    >
      {error ? (
        <Empty bad title={t("读不到登录着的设备", "Cannot read the devices")} note={errorText(error)}>
          <Button onClick={() => void read(listDevices())}>{t("再试一次", "Try again")}</Button>
        </Empty>
      ) : !devices ? <Skeleton rows={3} /> : (
        <Stack $gap={10}>
          <List>
            {devices.map((device) => (
              <li key={device.id}>
                <div>
                  {deviceName(device)} {device.current && <Tag tone="good">{t("就是这里", "This one")}</Tag>}
                  <p>
                    {device.current ? t("正在用", "In use") : <>{t("上次用是", "Last used")} <Ago at={device.seenAtMs} /></>}
                    {t("，", ", ")}{t("登录到", "signed in until")} <When at={device.untilMs} />
                  </p>
                </div>
                {device.current
                  ? <Button size="small" icon="power" onClick={signOut}>{t("退出…", "Sign out…")}</Button>
                  : (
                    <Button size="small" tone="redstone" busy={busy === device.id} aria-label={t(`让 ${deviceName(device)} 退出`, `Sign out ${deviceName(device)}`)} onClick={() => void forget(device.id, t(`${deviceName(device)} 退出了`, `${deviceName(device)} is signed out`))}>
                      {t("让它退出", "Sign it out")}
                    </Button>
                  )}
              </li>
            ))}
          </List>
          <Dim>{t("有不认识的就让它退出，再去服务器上换一个面板令牌。", "Sign out any you do not know, then change the panel token on the server.")}</Dim>
        </Stack>
      )}
    </Block>
  );
}

function About() {
  const snapshot = server.use((view) => view.snapshot);
  const directory = settings.use((view) => view.saved?.serverDirectory);
  if (!snapshot) return null;
  return (
    <Block title={t("版本和位置", "Version and place")}>
      <Stack $gap={10}>
        <Facts
          items={[
            ["Bamboo", snapshot.bambooVersion],
            ["Minecraft", t(`Java 版 ${snapshot.gameVersion}`, `Java Edition ${snapshot.gameVersion}`)],
            directory ? [t("服务器目录", "Server directory"), <span key="directory" style={{ userSelect: "text" }}>{directory}</span>] : null,
          ]}
        />
        {directory && (
          <Line>
            <Button size="small" icon="copy" onClick={() => void copyText(directory, t("目录复制好了", "Directory copied"))}>{t("复制目录", "Copy the path")}</Button>
            {snapshot.host.openFolders && <Button size="small" icon="folder" onClick={() => void openServerDir().catch(toast.bad)}>{t("打开文件夹", "Open the folder")}</Button>}
          </Line>
        )}
      </Stack>
    </Block>
  );
}

/** 「这个界面」：只管眼前这个窗口，点了就算，不用保存。 */
export function PanelRoom() {
  const panel = server.use((view) => view.snapshot?.host.kind === "panel");
  return (
    <Window label={t("这个界面", "This interface")}>
      <Stack $gap={22}>
        <Dim>{t("只管你眼前这个界面，改了马上算，不用保存。", "Only for the interface in front of you. Changes count at once, without saving.")}</Dim>
        <Look />
        {panel && <Devices />}
        <About />
      </Stack>
    </Window>
  );
}
