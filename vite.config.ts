import { resolve } from "node:path";
import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

export default defineConfig({
  plugins: [react(), tailwindcss()],
  clearScreen: false,
  server: {
    port: 5173,
    strictPort: true,
  },
  build: {
    target: ["es2021", "chrome105", "safari15"],
    rollupOptions: {
      input: {
        dock: resolve(__dirname, "index.html"),
        overlay: resolve(__dirname, "overlay.html"),
        avatar: resolve(__dirname, "avatar.html"),
      },
    },
  },
});
