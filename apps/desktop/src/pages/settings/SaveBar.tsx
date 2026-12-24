import { useEffect } from "react";
import styled, { keyframes } from "styled-components";

import { hrefTo, useRoute } from "../../app/route";
import { n, t } from "../../i18n";
import { fieldError, nameOf } from "../../settings/fields";
import { settings } from "../../state/settings";
import { Button, ConfirmDialog, Icon, Link, media, windowFace } from "../../ui";
import { dropAll, save, saving, visit, write, wrongFields } from "./save";

const rise = keyframes`
  from { transform: translateY(40px); opacity: 0; }
`;

/* 贴着看得见的底边，靠右。sticky 从外壳正文的内边距（60 像素）里面算起，最底下 46 像素是淡出去的。 / Just above the fading edge; sticky counts from inside the padding of the shell. */
const Bar = styled.div`
  position: sticky;
  z-index: 3;
  bottom: -10px;
  display: grid;
  gap: 8px;
  width: fit-content;
  max-width: 100%;
  margin: 16px 0 0 auto;
  padding: 12px 14px 14px;
  ${windowFace}
  background-color: rgb(28 32 44 / 0.98);
  animation: ${rise} 220ms var(--back);

  & > div {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 10px;
  }

  & > p {
    max-width: 560px;
    color: var(--bad);
    overflow-wrap: anywhere;
  }

  ${media.phone} {
    width: 100%;
    & > div > :first-child {
      flex: 1 0 100%;
    }
    & > div > button {
      flex: 1;
    }
  }
`;

const Notes = styled.pre`
  max-height: 200px;
  padding: 8px 12px;
  overflow: auto;
  border: 2px solid #000000;
  background: #f3e6cf;
  color: #2a1c0c;
  font: 14px / 22px var(--mono);
  user-select: text;
  white-space: pre-wrap;
`;

/** 存之前说一声：文件会整份重写，手写的注释留不住。 */
function LostNotes({ notes }: { notes: readonly string[] }) {
  return (
    <ConfirmDialog
      title={t("你写的注释会没掉", "Your comments will be lost")}
      icon={<Icon name="scroll" />}
      note={t(
        "server.properties 里有自己写的注释。在界面里保存会把整个文件重写一遍，设置都在，注释留不住。想留着就先抄走。",
        "server.properties has comments you wrote. Saving here rewrites the whole file: every setting stays, the comments do not. Copy them first if you need them.",
      )}
      cancel={t("先不存", "Do not save yet")}
      confirm={t("照样保存", "Save anyway")}
      width={560}
      onConfirm={write}
      onClose={() => saving.set({ ...saving.get(), notes: null })}
    >
      <Notes tabIndex={0} aria-label={t("会没掉的注释", "Comments that will be lost")}>{notes.join("\n")}</Notes>
    </ConfirmDialog>
  );
}

/** 有改动时从右下角冒出来的：几项没存、存、不要了。没存成的原因也在这里，不会自己消失。 */
export function SaveBar() {
  const view = settings.use((value) => value);
  const { error, notes } = saving.use((value) => value);
  const { rest } = useRoute();
  const count = Object.keys(view.draft).length;
  const clashes = view.clashes.length;

  useEffect(() => {
    const keys = (event: KeyboardEvent) => {
      if (!(event.ctrlKey || event.metaKey) || event.altKey || event.shiftKey || event.key.toLowerCase() !== "s") return;
      event.preventDefault();
      // 数字框离开时才交数，先让它交。 / Number boxes hand over their value on blur.
      const at = document.activeElement as HTMLElement | null;
      at?.blur();
      at?.focus({ preventScroll: true });
      void save();
    };
    window.addEventListener("keydown", keys);
    return () => window.removeEventListener("keydown", keys);
  }, []);

  if (!count || !view.saved) return null;
  const wrong = wrongFields(view);
  const value = { ...view.saved, ...view.draft };
  return (
    <Bar role="region" aria-label={t("没保存的改动", "Unsaved changes")}>
      {error && <p role="alert">{t("没存上，改动都还在。", "Not saved; your edits are still here.")} {error}</p>}
      {wrong.length > 0 && (
        <p role="status">
          {nameOf(wrong[0])}{t("：", ": ")}{fieldError(wrong[0], value)}{" "}
          {wrong.length > 1 && t(`还有 ${wrong.length - 1} 项也不对。`, `${n(wrong.length - 1, "more setting")} to fix.`)}{" "}
          <Button tone="link" onClick={() => visit(wrong[0])}>{t("去改", "Fix it")}</Button>
        </p>
      )}
      <div>
        <span role="status">
          {t(`${count} 项没保存`, `${n(count, "unsaved change")}`)}{" "}
          {rest[0] !== "changes" && <Link href={hrefTo("settings", "changes")}>{t("看看改了什么", "Review")}</Link>}
        </span>
        <Button disabled={view.saving} onClick={dropAll}>{t("不要了", "Discard")}</Button>
        <Button tone="bamboo" icon="check" busy={view.saving} disabled={wrong.length > 0} onClick={() => void save()}>
          {clashes ? t("都用我的，保存", "Save mine") : t("保存", "Save")}
        </Button>
      </div>
      {notes && <LostNotes notes={notes} />}
    </Bar>
  );
}
