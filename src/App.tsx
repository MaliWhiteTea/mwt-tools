import { invoke } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import { categories } from "./categories/registry";
import { Home } from "./components/Home";
import { BackIcon, MoonIcon, SunIcon } from "./components/Icons";
import { ThemeProvider, useTheme } from "./theme/ThemeContext";

function Shell() {
  const { theme, toggle } = useTheme();
  const [openId, setOpenId] = useState<string | null>(null);
  const current = categories.find((c) => c.id === openId);
  const Page = current?.component;

  return (
    <div className="app">
      <header className="topbar">
        {current && (
          <button className="ghost" onClick={() => setOpenId(null)} title="Ana ekran">
            <BackIcon />
          </button>
        )}
        <span className="brand">MWT Tools</span>
        {current && <span className="crumb">/ {current.title}</span>}
        <span className="spacer" />
        <button
          className="ghost"
          onClick={toggle}
          title={theme === "dark" ? "Açık temaya geç" : "Koyu temaya geç"}
        >
          {theme === "dark" ? <SunIcon /> : <MoonIcon />}
        </button>
      </header>
      <main className="content">{Page ? <Page /> : <Home onOpen={setOpenId} />}</main>
    </div>
  );
}

export default function App() {
  // A new version that never gets here is replaced by the previous one.
  useEffect(() => void invoke("update_works").catch(() => {}), []);
  return (
    <ThemeProvider>
      <Shell />
    </ThemeProvider>
  );
}
