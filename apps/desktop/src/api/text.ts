/**
 * 后端给人看的一句话，中英各一份，界面按当前语言挑。能用数据说清的不走这里：
 * 事件、原因、状态都给结构，句子由界面自己拼。
 *
 * A sentence from the backend in both languages; the UI picks one. Events, reasons and states
 * come as data instead, and the UI words them.
 */
export interface Text {
  zh: string;
  en: string;
}

/** 请求没做成。`text` 直接给用户看。 / A failed request; `text` is meant for the user. */
export class ApiError extends Error {
  readonly text: Text;

  constructor(text: Text) {
    super(text.zh);
    this.text = text;
  }
}

export const isText = (value: unknown): value is Text =>
  typeof value === "object" && value !== null && "zh" in value && "en" in value;
