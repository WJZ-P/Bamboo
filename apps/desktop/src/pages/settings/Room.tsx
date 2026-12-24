import { type ReactNode, useState } from "react";
import styled from "styled-components";

import { hrefTo } from "../../app/route";
import { formatSpan, n, t } from "../../i18n";
import { fieldError, FIELDS, type GroupId, PARTS, type PartId, type SettingField } from "../../settings/fields";
import { backups, rosters } from "../../state/lists";
import { settings } from "../../state/settings";
import { Ago, Block, Dim, Fold, Link, Notice, Stack, useNow, Window } from "../../ui";
import { ListEntry } from "./Motd";
import { SettingRow } from "./Row";

const Pointer = styled.p`
  color: var(--dim);
`;

/** 白名单开着而名单是空的，谁都进不来，包括自己。 */
function WhoIsListed() {
  const { value } = rosters.useAnswer();
  const on = settings.useValue("whiteList");
  if (!value) return null;
  const listed = value.whitelist.length + value.operators.length;
  if (on && !listed) {
    return (
      <Notice tone="wait" icon="warning" action={<Link tone="stone" size="small" href={hrefTo("players", "whitelist")}>{t("去加人", "Add people")}</Link>}>
        {t("名单还是空的：白名单开着的话谁都进不来，你自己也一样。开服以后先把名字加进去。", "The list is empty: with the whitelist on, nobody can join, you included. Add names once the server runs.")}
      </Notice>
    );
  }
  return (
    <Pointer>
      {t(`名单里有 ${value.whitelist.length} 个人。`, `${n(value.whitelist.length, "person", "people")} on the list.`)}{" "}
      <Link href={hrefTo("players", "whitelist")}>{t("看名单、加人", "See or add people")}</Link>
    </Pointer>
  );
}

function BackupState() {
  const { value } = backups.useAnswer();
  const now = useNow();
  if (!value) return null;
  const { last, nextAtMs, lastError } = value.status;
  return (
    <Stack $gap={8}>
      {lastError && (
        <Notice tone="bad">
          {t("上次没备份成：", "The last backup failed: ")}{t(lastError.error)}{t("，", ", ")}<Ago at={lastError.atMs} />
        </Notice>
      )}
      <Pointer>
        {last ? <>{t("上一份是 ", "The latest is from ")}<Ago at={last.createdAtMs} />{t("。", ".")}</> : t("还没有备份过。", "No backups yet.")}{" "}
        {nextAtMs !== null && (nextAtMs > now
          ? t(`下一次大约在 ${formatSpan(nextAtMs - now)}后。`, `The next is due in about ${formatSpan(nextAtMs - now)}.`)
          : t("下一次马上就到。", "The next is due any moment."))}{" "}
        <Link href={hrefTo("world", "backups")}>{t("看备份、恢复", "See and restore backups")}</Link>
      </Pointer>
    </Stack>
  );
}

/** 每一类顶上的：预览、现在怎么样、别的地方还有什么。 */
const HEADS: Partial<Record<GroupId, () => ReactNode>> = {
  basic: () => (
    <Stack $gap={8}>
      <ListEntry />
      <Dim>{t("朋友在「多人游戏」里看到的就是这样，边打边变。", "This is what friends see in their server list. It follows as you type.")}</Dim>
    </Stack>
  ),
  join: () => <WhoIsListed />,
  play: () => (
    <Pointer>
      {t("死亡不掉落、互相伤害、怪物破坏方块这些在", "Keeping items on death, player combat and mob griefing are among the ")}{" "}
      <Link href={hrefTo("world", "rules")}>{t("游戏规则", "game rules")}</Link>{t("里。", ".")}
    </Pointer>
  ),
  backup: () => <BackupState />,
};

const rowsOf = (group: GroupId, part?: PartId) => FIELDS.filter((field) => field.group === group && field.part === part);

const Rows = ({ fields, target }: { fields: readonly SettingField[]; target?: string }) => (
  <div>{fields.map((field) => <SettingRow key={field.key} field={field} target={field.key === target} />)}</div>
);

/** 平常不用动的一节：收着，里面有改动、有错、或者是冲着它来的就自己打开。 */
function Rare({ part, fields, target }: { part: PartId; fields: readonly SettingField[]; target?: string }) {
  const called = settings.use(({ saved, draft }) =>
    fields.some((field) => field.key === target || field.key in draft || (saved && fieldError(field, { ...saved, ...draft }) !== null)));
  const [open, setOpen] = useState<boolean>();
  return (
    <Fold title={t(PARTS[part].title)} icon="gear" end={n0(fields.length)} open={open ?? called} onToggle={() => setOpen(!(open ?? called))}>
      <Rows fields={fields} target={target} />
    </Fold>
  );
}
const n0 = (count: number) => t(`${count} 项`, n(count, "setting"));

/** 一类设置。 */
export function Room({ group, target }: { group: GroupId; target?: string }) {
  const Head = HEADS[group];
  const plain = rowsOf(group);
  const parts = [...new Set(FIELDS.filter((field) => field.group === group).flatMap(({ part }) => part ?? []))];
  return (
    <Window label={t("这一类设置", "Settings in this group")}>
      <Stack $gap={18}>
        {Head && <Head />}
        <Rows fields={plain} target={target} />
        {parts.map((part) => {
          const { title, note, rare } = PARTS[part];
          const fields = rowsOf(group, part);
          if (rare) return <Rare key={part} part={part} fields={fields} target={target} />;
          return (
            <Block key={part} title={t(title)}>
              {note && <Dim>{t(note)}</Dim>}
              <Rows fields={fields} target={target} />
            </Block>
          );
        })}
      </Stack>
    </Window>
  );
}
