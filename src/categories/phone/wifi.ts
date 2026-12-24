import { useState } from "react";
import { phoneWifiClose, phoneWifiOpen, phoneWifiReconnect, WifiPhone } from "./api";

const STORAGE_KEY = "mwt-wifi-phone";

function load(): WifiPhone | null {
  try {
    const saved = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "null");
    return typeof saved?.address === "string" && typeof saved?.id === "string" ? saved : null;
  } catch {
    return null;
  }
}

export type WifiTask = "open" | "reconnect" | "close";

/** Wireless access, and the phone that was left open to it. */
export function useWifi() {
  const [phone, setPhone] = useState(load);
  const [task, setTask] = useState<WifiTask | null>(null);
  const [error, setError] = useState<string | null>(null);

  function remember(next: WifiPhone | null) {
    setPhone(next);
    if (next) localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
    else localStorage.removeItem(STORAGE_KEY);
  }

  async function run<T extends WifiPhone | null>(kind: WifiTask, work: () => Promise<T>) {
    setTask(kind);
    setError(null);
    try {
      const result = await work();
      remember(result);
      return { result };
    } catch (e) {
      setError(String(e));
      return null;
    } finally {
      setTask(null);
    }
  }

  return {
    phone,
    task,
    error,
    clearError: () => setError(null),
    forget: () => {
      remember(null);
      setError(null);
    },
    open: (serial: string) => run("open", () => phoneWifiOpen(serial)),
    reconnect: () => run("reconnect", () => phoneWifiReconnect(phone!)),
    close: (serial: string) => run("close", () => phoneWifiClose(serial).then(() => null)),
  };
}

export type Wifi = ReturnType<typeof useWifi>;
