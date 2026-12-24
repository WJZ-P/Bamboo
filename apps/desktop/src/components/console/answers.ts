import { runCommand } from "../../api";
import { createStore } from "../../state/store";
import { errorText } from "../../state/toastStore";

/** 最近发的一条命令和它的结果，换页再回来还在。 / The last command and what came of it. */
export interface Answer {
  line: string;
  state: "busy" | "ok" | "bad";
  output: readonly string[];
}
export const answer = createStore<Answer | null>(null);

/** 发一条命令，结果进 {@link answer}。`why` 是这边看出来错在哪，服务器只会说英文。 */
export async function send(line: string, why?: string) {
  const own: Answer = { line, state: "busy", output: [] };
  answer.set(own);
  let done: Answer;
  try {
    const { ok, output } = await runCommand(line);
    done = { line, state: ok ? "ok" : "bad", output: !ok && why ? [why, ...output] : output };
  } catch (reason) {
    done = { line, state: "bad", output: [errorText(reason)] };
  }
  // 又发了一条，前一条的结果只留在日志里。 / A newer command has taken its place.
  if (answer.get() === own) answer.set(done);
}
