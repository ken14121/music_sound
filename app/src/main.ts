import { mount } from "svelte";
import App from "./App.svelte";
import "./app.css";

// 画面だけを作るときは、エンジンの代わりに見本の値を返す。製品版には入らない
if (import.meta.env.DEV && !("__TAURI_INTERNALS__" in window)) {
  const { installMock } = await import("./dev-mock");
  installMock();
}

const target = document.getElementById("app");
if (target) mount(App, { target });
