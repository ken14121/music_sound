import { svelte } from "@sveltejs/vite-plugin-svelte";
import { defineConfig } from "vite";

export default defineConfig({
  plugins: [svelte()],
  clearScreen: false,
  server: { port: 5173, strictPort: true },
  // WebView2は常に新しいChromiumなので、古いブラウザ向けの変換は要らない
  build: { target: "es2022" },
});
