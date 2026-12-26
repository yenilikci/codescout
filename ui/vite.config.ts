import tailwindcss from '@tailwindcss/vite';
import { vibe } from '@usevibejs/compiler/vite';
import { defineConfig } from 'vitest/config';

export default defineConfig({
    plugins: [vibe(), tailwindcss()],
    // `codescout serve` answers the API while `npm run dev` serves the UI.
    server: { proxy: { '/api': 'http://127.0.0.1:7700' } },
    test: { environment: 'jsdom', include: ['src/**/*.test.ts'] },
});
