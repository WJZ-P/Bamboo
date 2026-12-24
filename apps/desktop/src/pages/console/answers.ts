import { runCommand, say } from "../../api";
import { errorText, n, t } from "../../i18n";
import { readList, writeList } from "../../state/prefs";
import { createStore } from "../../state/store";

/** 说过的话、发过的命令和它们的结果，和日志分开放。换页再回来还在。 / What was sent and what came of it. */
export interface Answer {
  id: number;
  line: string;
  kind: "command" | "say";
  state: "busy" | "ok" | "bad";
  output: readonly string[];
}
export const answers = createStore<readonly Answer[]>([]);
const KEPT = 1;
let count = 0;

export const forget = () => answers.set(answers.get().filter(({ state }) => state === "busy"));

const HISTORY = "bamboo.console.sent";
const MOST = 100;
/** 发过的，新的在前。 / Sent lines, newest first. */
export const history = () => readList(HISTORY);

/** `/` 开头是命令，别的是说给大家听的。结果进 {@link answers}。`why` 是这边看出来错在哪，服务器只会说英文。 */
export async function send(text: string, why?: string) {
  const line = text.trim();
  const command = line.startsWith("/");
  if (!line || line === "/") return;
  writeList(HISTORY, [line, ...history().filter((other) => other !== line)].slice(0, MOST));
  const id = (count += 1);
  const put = (answer: Omit<Answer, "id" | "line" | "kind">) => {
    const own: Answer = { id, line, kind: command ? "command" : "say", ...answer };
    const others = answers.get().filter((other) => other.id !== id);
    // 做完的只留最近几条，还在做的一直留着。 / Unfinished ones always stay.
    const all = [...others, own].sort((a, b) => a.id - b.id);
    answers.set(all.filter((other, at) => other.state === "busy" || at >= all.length - KEPT));
  };
  put({ state: "busy", output: [] });
  try {
    if (command) {
      const { ok, output } = await runCommand(line);
      put({ state: ok ? "ok" : "bad", output: !ok && why ? [why, ...output] : output });
    } else {
      const { reached } = await say(line, "chat");
      put({ state: "ok", output: [reached ? t(`${reached} 个人听到了`, `${n(reached, "player")} heard it`) : t("没人在线，没有人听到", "Nobody is online to hear it")] });
    }
  } catch (reason) {
    put({ state: "bad", output: [errorText(reason)] });
  }
}
