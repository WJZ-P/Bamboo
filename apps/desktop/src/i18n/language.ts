import { useSyncExternalStore } from "react";

import type { Text } from "../api/text";

/**
 * 两种语言写在一起：`t("停止服务器", "Stop server")`。少写一个英文编译就不过，看代码也知道界面上写的是什么。
 *
 * - 组件里、函数里随手写的用 `t`；要套标签的句子两边都给 JSX。
 * - 模块顶层的常量那时还不知道用哪种语言，用 `L("视距", "View distance")` 存两份，显示时再 `t(LABEL)`。
 *   后端给的 `Text` 也是这个样子，一样交给 `t`。
 * - 英文的单复数用 `n(3, "player")`。日期、数字、大小、列举都在 `format.ts`，跟着语言走。
 *
 * Both languages sit side by side in the code. A missing translation is a type error, and the source
 * reads like the screen. Use `t` where it renders and `L` for module-level constants.
 */
export type Language = "zh" | "en";
/** 设置里选的：跟随系统，或者定死一种。 / What the settings page offers. */
export type LanguageChoice = "system" | Language;

const KEY = "bamboo.language";
const watchers = new Set<() => void>();

/** 系统排在最前面的那种；简体繁体都先给中文。 / Every Chinese locale gets Chinese. */
const system = (): Language =>
  typeof navigator === "undefined" || navigator.language.toLowerCase().startsWith("zh") ? "zh" : "en";

function stored(): LanguageChoice {
  try {
    const value = localStorage.getItem(KEY);
    return value === "zh" || value === "en" ? value : "system";
  } catch {
    return "system";
  }
}

let choice = typeof localStorage === "undefined" ? "system" : stored();
let current: Language = choice === "system" ? system() : choice;

function apply() {
  current = choice === "system" ? system() : choice;
  if (typeof document !== "undefined") document.documentElement.lang = current === "zh" ? "zh-CN" : "en";
  watchers.forEach((watcher) => watcher());
}

if (typeof window !== "undefined") {
  apply();
  window.addEventListener("languagechange", apply);
}

/** 现在显示的是哪一种。 / The language on screen now. */
export const language = (): Language => current;
export const languageChoice = (): LanguageChoice => choice;

export function setLanguage(next: LanguageChoice) {
  choice = next;
  try {
    if (next === "system") localStorage.removeItem(KEY);
    else localStorage.setItem(KEY, next);
  } catch {
    // 存不了就只管这一次。 / Without storage it lasts for this visit.
  }
  apply();
}

const subscribe = (watcher: () => void) => {
  watchers.add(watcher);
  return () => {
    watchers.delete(watcher);
  };
};

/**
 * 只给最外面那一层用：拿它当 `key`，换语言就整页重建。没填完的东西要放在 store 里，才不会跟着没了。
 *
 * For the root only: key the tree by it, so switching rebuilds the page. Drafts live in stores.
 */
export const useLanguage = () => useSyncExternalStore(subscribe, language, language);
export const useLanguageChoice = () => useSyncExternalStore(subscribe, languageChoice, languageChoice);

export function t(text: Text): string;
export function t(zh: string, en: string): string;
export function t<T>(zh: T, en: T): T;
export function t(zh: unknown, en?: unknown): unknown {
  return en === undefined ? (zh as Text)[current] : current === "zh" ? zh : en;
}

export const L = (zh: string, en: string): Text => ({ zh, en });

const plural = new Intl.PluralRules("en");
const grouped = new Intl.NumberFormat("en");

/** 英文里带数的名词：`n(1, "player")` 是 1 player，`n(3, "person", "people")` 是 3 people。 */
export const n = (count: number, one: string, many = `${one}s`) =>
  `${grouped.format(count)} ${plural.select(count) === "one" ? one : many}`;

/**
 * 给人看的原因。后端的错误两种语言都带，别的错误照原文。
 *
 * The reason to show for a failure. Backend errors carry both languages.
 */
export function errorText(error: unknown): string {
  if (typeof error === "object" && error !== null) {
    if ("text" in error && typeof error.text === "object") return t(error.text as Text);
    if (error instanceof Error && error.message) return error.message;
  }
  return String(error);
}
