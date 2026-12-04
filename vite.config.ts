import { svelte } from "@sveltejs/vite-plugin-svelte"
import tailwindcss from "@tailwindcss/vite"
import process from "node:process"
import { defineConfig } from "vite"

const host = process.env["TAURI_DEV_HOST"]

// https://vite.dev/config/
export default defineConfig({
    plugins: [tailwindcss(), svelte()],
    // Relative asset paths: the site serves this build under /rollport/demo/.
    base: "./",

    // Vite options tailored for Tauri development and only applied in `tauri dev` or `tauri build`
    //
    // 1. prevent Vite from obscuring rust errors
    clearScreen: false,
    // 2. tauri expects a fixed port, fail if that port is not available
    server: {
        port: 1420,
        strictPort: true,
        host: host ?? false,
        ...(host ? { hmr: { protocol: "ws", host, port: 1421 } } : {}),
        watch: {
            // 3. tell Vite to ignore watching `src-tauri`
            ignored: ["**/src-tauri/**"],
        },
    },
})
