import { useCallback, useSyncExternalStore } from "react";

/**
 * 存在 localStorage 里的界面偏好，读写失败就只在这次会话里生效。
 * Interface preferences kept in localStorage; without storage they last one session.
 */
const memory = new Map<string, string>();
const listeners = new Set<() => void>();

function read(key: string): string | null {
  if (memory.has(key)) {
    return memory.get(key) ?? null;
  }
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

function write(key: string, value: string) {
  memory.set(key, value);
  try {
    localStorage.setItem(key, value);
  } catch {
    // 存不了就只留在内存里。
  }
  listeners.forEach((listener) => listener());
}

const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
};

/** 一个只有几种取值的偏好。存的值不在 `choices` 里时用第一个。 */
export function usePref<T extends string>(key: string, choices: readonly T[]) {
  const raw = useSyncExternalStore(subscribe, () => read(key));
  const value = choices.includes(raw as T) ? (raw as T) : choices[0];
  const set = useCallback((next: T) => write(key, next), [key]);
  return [value, set] as const;
}

export function readList(key: string): string[] {
  try {
    const parsed: unknown = JSON.parse(read(key) ?? "[]");
    return Array.isArray(parsed) ? parsed.filter((item) => typeof item === "string") : [];
  } catch {
    return [];
  }
}

export function writeList(key: string, items: string[]) {
  write(key, JSON.stringify(items));
}

export function useColorMode() {
  return usePref("bamboo.theme", ["dark", "light"] as const);
}
