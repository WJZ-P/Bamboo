import { type ReactNode, useEffect, useRef, useState } from "react";
import styled from "styled-components";

import { openServerDir, type ServerSettings } from "../../api";
import { go, hrefTo, useRoute } from "../../app/route";
import { errorText, L, t } from "../../i18n";
import { describe, fieldError, fieldOf } from "../../settings/fields";
import { server } from "../../state/server";
import { settings } from "../../state/settings";
import { createStore } from "../../state/store";
import { readWorld, world } from "../../state/world";
import { Button, Choices, Dim, Facts, Field, Fold, Icon, Input, Lever, Line, Link, media, Notice, Sign, Stack, toast, Window } from "../../ui";
import { ListEntry } from "../settings/Motd";
import { launch, startServer } from "./launch";

/**
 * 第一次开服：告示牌带着走四步，每一步都有现成的答案，随时可以「就这样开服」。填的都是真的设置，
 * 攒在设置的草稿里，走开再回来还在；最后一步才存。
 *
 * The first start, four steps along a sign. Every step has a ready answer and can be skipped. What is
 * filled in are real settings, kept as edits until the last step saves them.
 */
type Friends = "me" | "wifi" | "far";
/** 朋友在哪只决定要说什么，不是设置，所以放在这里；换语言、换页都还记得。 */
const plan = createStore<{ friends: Friends | null }>({ friends: null });

const STEPS = [
  L("起个名字", "Give it a name"),
  L("谁会来玩", "Who will play"),
  L("怎么玩", "How to play"),
  L("开服", "Start"),
];
const at = (step: number) => go("home", "first", step);

const Nav = styled(Line)`
  margin-top: 4px;

  ${media.phone} {
    & > button {
      flex: 1 1 auto;
    }
  }
`;

const useSetting = <K extends keyof ServerSettings>(key: K) =>
  [settings.useValue(key)!, (value: ServerSettings[K]) => settings.edit(key, value)] as const;

/** 存下来，再开服。没存成、别处也改了，都说在这里。 */
async function saveAndStart() {
  launch.set({ busy: true, failed: null });
  try {
    if (Object.keys(settings.get().draft).length) {
      const { saved } = await settings.save();
      if (!saved) {
        launch.set({ busy: false, failed: t("别处也在改设置，没存上。看一眼再开一次。", "The settings were also changed elsewhere and were not saved. Have a look and try again.") });
        return;
      }
    }
    launch.set({ busy: false, failed: null });
  } catch (error) {
    launch.set({ busy: false, failed: errorText(error) });
    return;
  }
  await startServer();
}

/** 有以前的存档：放进来，认得出就不再是第一次了。 / An existing world ends the introduction. */
function OldWorld() {
  const [open, setOpen] = useState(false);
  const [name, setName] = useSetting("levelName");
  const directory = settings.use((view) => view.saved?.serverDirectory);
  const folders = server.use((view) => view.snapshot?.host.openFolders);
  const [busy, setBusy] = useState(false);
  const [wrong, setWrong] = useState<string>();
  const bad = fieldError(fieldOf("levelName")!, { levelName: name } as ServerSettings);
  const look = async () => {
    setBusy(true);
    setWrong(undefined);
    try {
      if (Object.keys(settings.get().draft).length) {
        const { saved } = await settings.save();
        if (!saved) throw new Error(t("别处也在改设置，没存上，再试一次。", "The settings were also changed elsewhere. Try again."));
      }
      await readWorld();
      const { info, error } = world.get();
      if (error) throw error;
      if (info?.source === "none") setWrong(t(`没找到「${name}」。文件夹要直接放在服务器目录里，打开它能看到 level.dat。`, `"${name}" was not found. The folder goes right into the server directory, with level.dat inside it.`));
      else toast({ title: t("找到了", "Found it"), text: t(`开服就进「${name}」`, `The server will open "${name}"`), icon: "map" });
    } catch (error) {
      setWrong(errorText(error));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Fold title={t("有以前的存档？", "Already have a world?")} icon="folder" open={open} onToggle={() => setOpen(!open)}>
      <p>{t("把整个存档文件夹拷进服务器目录，再把文件夹的名字填在下面。", "Copy the whole world folder into the server directory, then enter the folder's name below.")}</p>
      <Dim style={{ userSelect: "text", overflowWrap: "anywhere" }}>{directory}</Dim>
      {folders && <div><Button size="small" icon="folder" onClick={() => void openServerDir().catch(toast.bad)}>{t("打开服务器目录", "Open the server directory")}</Button></div>}
      <Field label={t("文件夹的名字", "Name of the folder")} error={bad ?? wrong}>
        <Input mono spellCheck={false} value={name} onChange={setName} />
      </Field>
      <div><Button size="small" busy={busy} disabled={Boolean(bad)} onClick={() => void look()}>{t("就用这个存档", "Use this world")}</Button></div>
    </Fold>
  );
}

function Name() {
  const [motd, setMotd] = useSetting("motd");
  const factory = settings.use((view) => view.defaults?.motd ?? "");
  return (
    <>
      <Field label={t("服务器叫什么", "What is it called?")} note={t("朋友在服务器列表里会看到，以后随时能改。", "Friends see it in their server list. You can change it any time.")}>
        <Input maxLength={60} value={motd === factory ? "" : motd} placeholder={t("比如：竹林小镇", "Such as: Bamboo Village")} onChange={(name) => setMotd(name || factory)} />
      </Field>
      <ListEntry />
      <OldWorld />
    </>
  );
}

function Who() {
  const friends = plan.use((value) => value.friends);
  const [online, setOnline] = useSetting("onlineMode");
  const [listed, setListed] = useSetting("whiteList");
  const [far, setFar] = useSetting("publicAddress");
  const port = settings.useValue("port");
  const wrong = fieldError(fieldOf("publicAddress")!, { publicAddress: far } as ServerSettings);
  return (
    <>
      <Field label={t("谁会来玩？", "Who will play?")}>
        <Choices<Friends>
          look="block"
          value={friends}
          options={[
            { value: "me", label: t("就我自己", "Just me"), icon: "head" },
            { value: "wifi", label: t("同一个 Wi-Fi 的", "Same Wi-Fi"), icon: "signal" },
            { value: "far", label: t("外地的朋友", "Friends elsewhere"), icon: "map" },
          ]}
          onChange={(next) => plan.set({ friends: next })}
        />
      </Field>
      {friends === "me" && <Dim>{t("开好以后，在这台电脑上的「多人游戏」里填 localhost 就能进。以后想叫人来也不用重开。", "Once it runs, join from this computer with the address localhost. You can invite people later without starting over.")}</Dim>}
      {friends === "wifi" && <Dim>{t("开好以后，要填的地址会写在告示牌上，点一下就能复制给他们。系统弹出防火墙的窗口时点「允许」。", "Once it runs, the address is on the sign, one press from being copied. If a firewall window pops up, allow it.")}</Dim>}
      {friends === "far" && (
        <>
          <Dim>
            {t(
              `外地的朋友要能找到你家：在路由器上把 TCP 端口 ${port} 转到这台电脑，或者大家一起装 Tailscale、ZeroTier 这类组网软件。可以先开服，回头再弄。`,
              `Friends elsewhere need a way in: forward TCP port ${port} on your router to this computer, or have everyone use a network app such as Tailscale or ZeroTier. You can start now and sort it out later.`,
            )}
          </Dim>
          <Field label={t("他们填的地址（知道就写，不知道先空着）", "The address they will use (leave empty if you do not know yet)")} error={wrong}>
            <Input mono spellCheck={false} value={far} placeholder="play.example.com" onChange={setFar} />
          </Field>
        </>
      )}
      <Field label={t("大家都有正版账号吗？", "Does everyone have a paid Minecraft account?")}>
        <Choices
          value={online ? "yes" : "no"}
          options={[{ value: "yes", label: t("都有", "Everyone") }, { value: "no", label: t("有人没有", "Not everyone") }]}
          onChange={(next) => setOnline(next === "yes")}
        />
      </Field>
      {!online && <Notice tone="wait" icon="warning">{t("会关掉正版验证：没买的也能进，但谁都可以冒用别人的名字，连你的也行。要叫外人来的话，最好把下面的白名单开上。", "This turns off account checks. People without a paid account can join, but anyone can use anyone's name, even yours. With strangers around, turn on the whitelist below.")}</Notice>}
      <Lever on={listed} onChange={setListed} note={listed
        ? t("开好以后先去「玩家」页把名字加进去，你自己的也要加，不然谁都进不来。", "Once it runs, add names on the players page first, your own too, or nobody can join.")
        : t("现在不开，知道地址的人都能进来。", "Off for now: anyone with the address can join.")}
      >
        {t("只让名单里的人进来", "Only let listed people in")}
      </Lever>
    </>
  );
}

function Play() {
  const [difficulty, setDifficulty] = useSetting("difficulty");
  const [mode, setMode] = useSetting("gameMode");
  const [seed, setSeed] = useSetting("levelSeed");
  const [type, setType] = useSetting("levelType");
  const [hardcore, setHardcore] = useSetting("hardcore");
  const factory = settings.use((view) => view.defaults);
  const [open, setOpen] = useState(() => Boolean(factory && (seed !== factory.levelSeed || type !== factory.levelType || hardcore !== factory.hardcore)));
  return (
    <>
      <Field label={t("难度", "Difficulty")} note={hardcore ? t("极限模式一直是困难。", "Hardcore is always hard.") : undefined}>
        <Choices
          look="block"
          disabled={hardcore}
          value={hardcore ? "hard" : difficulty}
          options={[
            { value: "peaceful", label: t("和平", "Peaceful"), icon: "sapling", note: t("没有怪物，不会饿", "No monsters, no hunger") },
            { value: "easy", label: t("简单", "Easy"), icon: "bread" },
            { value: "normal", label: t("普通", "Normal"), icon: "shield" },
            { value: "hard", label: t("困难", "Hard"), icon: "sword", note: t("会饿死，僵尸能砸门", "Hunger can kill, zombies break doors") },
          ]}
          onChange={setDifficulty}
        />
      </Field>
      <Field label={t("玩法", "Game mode")}>
        <Choices
          look="block"
          value={mode}
          options={[
            { value: "survival", label: t("生存", "Survival"), icon: "pickaxe", note: t("自己挖、自己造", "Dig, craft, survive") },
            { value: "creative", label: t("创造", "Creative"), icon: "grass", note: t("东西随便拿，会飞", "Everything at hand, and flying") },
            { value: "adventure", label: t("冒险", "Adventure"), icon: "map", note: t("不能随便挖，玩地图用", "No free digging, for custom maps") },
          ]}
          onChange={setMode}
        />
      </Field>
      <Fold title={t("想要特别的世界？", "Want a special world?")} icon="grass" open={open} onToggle={() => setOpen(!open)}>
        <Dim>{t("这几样只在建世界的时候用一次，以后改不了。", "These are used once, when the world is made, and cannot be changed later.")}</Dim>
        <Field label={t("种子", "Seed")} note={t("同一个种子长出来的地形一样。", "The same seed grows the same land.")}>
          <Input mono spellCheck={false} value={seed} placeholder={t("空着就随机", "Random when empty")} onChange={setSeed} />
        </Field>
        <Field label={t("地形", "Terrain")}>
          <Choices
            value={type}
            options={[
              { value: "normal", label: t("普通", "Normal") }, { value: "flat", label: t("超平坦", "Superflat") },
              { value: "largeBiomes", label: t("巨型生物群系", "Large biomes") }, { value: "amplified", label: t("放大化", "Amplified") },
            ]}
            onChange={setType}
          />
        </Field>
        <Lever on={hardcore} onChange={setHardcore} note={t("只有一条命，死了只能旁观。", "One life. The dead can only watch.")}>{t("极限模式", "Hardcore")}</Lever>
      </Fold>
    </>
  );
}

function Ready() {
  const saved = settings.use((view) => view.saved)!;
  const draft = settings.use((view) => view.draft);
  const friends = plan.use((view) => view.friends);
  const value = { ...saved, ...draft };
  const say = (key: "difficulty" | "gameMode") => describe(fieldOf(key)!, value[key]);
  return (
    <>
      <Facts
        items={[
          [t("名字", "Name"), value.motd.split("\n")[0]],
          [t("怎么玩", "Gameplay"), value.hardcore ? t(`极限模式，${say("gameMode")}`, `Hardcore, ${say("gameMode")}`) : t(`${say("gameMode")}，${say("difficulty")}`, `${say("gameMode")}, ${say("difficulty")}`)],
          [t("谁能进来", "Who can join"), [
            value.whiteList ? t("名单里的人", "People on the list") : t("知道地址的人", "Anyone with the address"),
            value.onlineMode ? t("要有正版账号", "with a paid account") : t("没有正版也行", "paid account or not"),
          ].join(t("，", ", "))],
          [t("最多几个人", "Player limit"), String(value.maxPlayers)],
        ]}
      />
      <Dim>
        {t("第一次要现生成一块地形，会比以后慢一点。", "The first start makes new terrain, so it takes a little longer than later ones.")}{" "}
        {friends && friends !== "me" && t("开好以后，告示牌上就有给朋友的地址。", "Once it runs, the sign shows the address for your friends.")}
      </Dim>
      <Dim>{t("别的都用缺省的，开了以后在", "Everything else uses the defaults. Change it later in the")} <Link href={hrefTo("settings")}>{t("设置", "settings")}</Link>{t("里随时能改。", ".")}</Dim>
    </>
  );
}

const PAGES: readonly (() => ReactNode)[] = [Name, Who, Play, Ready];

export const useStep = () => {
  const { rest } = useRoute();
  const step = rest[0] === "first" ? Number(rest[1]) : 1;
  return step >= 1 && step <= STEPS.length ? Math.floor(step) : 1;
};

/** 左边：告示牌说第几步，底下是这一步要填的。 */
export function FirstSteps() {
  const step = useStep();
  const ready = settings.use((view) => view.saved !== null);
  const { busy, failed } = launch.use((value) => value);
  const wrong = settings.use(({ saved, draft }) =>
    saved ? ["publicAddress", "levelName"].find((key) => fieldError(fieldOf(key)!, { ...saved, ...draft })) : undefined);
  const box = useRef<HTMLElement>(null);
  const shown = useRef(step);
  // 换了一步，焦点跟到新的这一步。 / Focus follows to the next step.
  useEffect(() => {
    if (shown.current === step) return;
    shown.current = step;
    box.current?.querySelector<HTMLElement>("input, [role=radio][tabindex='0'], button")?.focus({ preventScroll: true });
    box.current?.scrollIntoView({ block: "nearest" });
  }, [step]);
  const Step = PAGES[step - 1];
  const last = step === STEPS.length;
  return (
    <Stack $gap={0}>
      <Sign
        title={t("第一次开服", "Your first server")}
        lines={[
          t(`第 ${step} 步，共 ${STEPS.length} 步`, `Step ${step} of ${STEPS.length}`),
          [
            t("先给它起个名字", "Start with a name"), t("朋友从哪来，都是什么人", "Where friends are, and who they are"),
            t("选个喜欢的玩法", "Pick what you like"), t("看一眼，没问题就开", "Look it over, then start"),
          ][step - 1],
        ]}
      />
      {ready && (
        <Window ref={box} title={t(STEPS[step - 1])}>
          <Stack $gap={18}>
            <Step />
            {failed && <Notice tone="bad" action={<Link tone="stone" size="small" href={hrefTo("settings", "network", "port")}>{t("换个端口", "Use another port")}</Link>}>{t("没开起来。", "It did not start.")} {failed}</Notice>}
            <Nav>
              {step > 1 && <Button icon="back" onClick={() => at(step - 1)}>{t("上一步", "Back")}</Button>}
              {last
                ? <Button tone="bamboo" size="big" icon="play" busy={busy} disabled={Boolean(wrong)} onClick={() => void saveAndStart()}>{t("开服！", "Start!")}</Button>
                : <Button tone="bamboo" disabled={Boolean(wrong)} onClick={() => at(step + 1)}>{t("下一步", "Next")}</Button>}
              {!last && <Button tone="bare" busy={busy} disabled={Boolean(wrong)} onClick={() => void saveAndStart()}>{t("不挑了，直接开服", "Skip the rest and start")}</Button>}
            </Nav>
          </Stack>
        </Window>
      )}
    </Stack>
  );
}

const Path = styled.ol`
  display: grid;
  gap: 4px;

  & > li > a {
    display: flex;
    align-items: center;
    gap: 12px;
    min-height: 44px;
    padding: 6px 10px;
    border: 2px solid transparent;
    background: rgb(0 0 0 / 0.34);
  }

  & > li > a[aria-current] {
    border-color: #ffffff;
  }

  & i {
    display: grid;
    flex: none;
    place-items: center;
    width: 28px;
    height: 28px;
    border: 2px solid #000000;
    background: rgb(0 0 0 / 0.5);
    color: var(--green);
    font-style: normal;
  }

  ${media.mouse} {
    & > li > a:hover {
      border-color: #ffffff;
      background: rgb(255 255 255 / 0.12);
    }
  }
`;

/** 右边：四步走到哪了，点一下回去改。 */
export function FirstPath() {
  const step = useStep();
  return (
    <Window title={t("四步就好", "Four steps")}>
      <Stack>
        <Path>
          {STEPS.map((name, index) => (
            <li key={index}>
              <a href={hrefTo("home", "first", index + 1)} aria-current={index + 1 === step ? "step" : undefined}>
                <i>{index + 1 < step ? <Icon name="check" /> : index + 1}</i>
                {t(name)}
              </a>
            </li>
          ))}
        </Path>
        <Dim>{t("每一步都有现成的答案，不想管就一路点「下一步」。以后差不多都能改。", "Every step has an answer ready, so you can just press Next. Almost everything can be changed later.")}</Dim>
      </Stack>
    </Window>
  );
}
