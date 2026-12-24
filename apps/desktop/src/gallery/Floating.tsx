import { useState } from "react";

import { t } from "../i18n";
import {
  ask, Button, copyText, Dialog, Facts, Field, Head, HoldButton, Input, MenuButton, PopoverButton, Tick, toast,
} from "../ui";
import { PEOPLE } from "./data";
import { Group, Sample } from "./Sample";

function Ban({ onClose }: { onClose: () => void }) {
  const [why, setWhy] = useState("");
  const [ip, setIp] = useState(false);
  const { id, name } = PEOPLE[2];
  return (
    <Dialog
      title={t(`封禁 ${name}`, `Ban ${name}`)}
      icon={<Head id={id} />}
      note={t("他现在在线，会被请出去", "They are online and will be removed")}
      onClose={onClose}
      actions={
        <>
          <Button onClick={onClose}>{t("算了", "Never mind")}</Button>
          <HoldButton
            onDone={() => {
              onClose();
              toast({ title: t(`${name} 被封了`, `${name} is banned`), text: t("在「封禁」里能放出来", "You can undo it under Banned"), icon: "barrier" });
            }}
          >
            {t("按住封禁", "Hold to ban")}
          </HoldButton>
        </>
      }
    >
      <Field label={t("为什么", "Why")} note={t("他会看到这句话", "They will see this")}>
        <Input value={why} onChange={setWhy} placeholder={t("拆了别人的仓库", "Wrecked someone's storage")} />
      </Field>
      <Tick on={ip} onChange={setIp}>
        {t("连这个网络地址一起封", "Ban this network address too")}
      </Tick>
    </Dialog>
  );
}

export function Floating() {
  const [open, setOpen] = useState(false);
  return (
    <Group id="floating" title={t("弹窗、菜单、通知", "Dialogs, menus and toasts")}>
      <Sample name={t("箱子界面那样的弹窗", "Dialogs")}>
        <Button onClick={() => setOpen(true)}>{t("封禁…", "Ban…")}</Button>
        <Button
          onClick={() =>
            void ask({
              title: t("现在重启？", "Restart now?"), icon: null, note: t("9 个人会断开，大约 5 秒后能再进来", "9 players will drop and can rejoin in about 5 s"),
              confirm: t("重启", "Restart"), run: () => new Promise((done) => setTimeout(done, 1200)),
            }).then((yes) => yes && toast({ title: t("重启好了", "Restarted"), icon: "restart" }))
          }
        >
          {t("问一句", "Ask")}
        </Button>
        <Button
          onClick={() =>
            void ask({
              title: t("删掉这份备份？", "Delete this backup?"), note: t("删了找不回来", "It cannot be brought back"), confirm: t("按住删除", "Hold to delete"), danger: true,
              run: () => Promise.reject(new Error(t("文件正在被别的程序用着", "Another program is using the file"))),
            })
          }
        >
          {t("危险的，会失败", "Dangerous, fails")}
        </Button>
        {open && <Ban onClose={() => setOpen(false)} />}
      </Sample>
      <Sample name={t("菜单和小窗口", "Menus and popovers")}>
        <MenuButton
          items={[
            { label: t("传送到他身边", "Teleport to them"), icon: "enderEye", onClick: () => toast(t("过去了", "Done")) },
            { label: t("看背包", "Open inventory"), icon: "chest", onClick: () => {} },
            { label: t("给 OP", "Make operator"), icon: "crown", note: t("什么都能改", "They can change anything"), onClick: () => {} },
            { label: t("他已经走了", "They have left"), icon: "head", disabled: true, onClick: () => {} },
            { label: t("封禁…", "Ban…"), icon: "barrier", danger: true, onClick: () => setOpen(true) },
          ]}
        >
          {t("更多", "More")}
        </MenuButton>
        <PopoverButton
          panelLabel={t("地址", "Addresses")}
          panel={(close) => (
            <>
              <Facts items={[[t("家里", "At home"), "192.168.1.20:25565"], [t("外面", "Outside"), t("还没设", "Not set")]]} />
              <Button
                size="small"
                onClick={() => {
                  close();
                  void copyText("192.168.1.20:25565", t("地址复制好了", "Address copied"));
                }}
              >
                {t("复制", "Copy")}
              </Button>
            </>
          )}
        >
          {t("地址", "Address")}
        </PopoverButton>
      </Sample>
      <Sample name={t("通知：从右上滑进来", "Toasts slide in from the right")}>
        <Button size="small" onClick={() => toast({ title: t("有人进来了", "Someone joined"), text: t("竹子熊 第一次来", "Bamboo_Bear, for the first time"), icon: "head" })}>
          {t("来一个新人", "Someone new")}
        </Button>
        <Button size="small" onClick={() => toast({ title: t("移出白名单了", "Removed from the list"), icon: "shield" }, { label: t("撤销", "Undo"), run: () => toast(t("放回去了", "Put back")) })}>
          {t("能反悔的", "Undoable")}
        </Button>
        <Button size="small" onClick={() => toast.bad({ title: t("插件出错了", "A plugin failed"), text: t("箱子菜单：第 41 行的命令不存在", "Chest menus: unknown command on line 41"), icon: "plugin" })}>
          {t("来一条报错", "A failure")}
        </Button>
      </Sample>
    </Group>
  );
}
