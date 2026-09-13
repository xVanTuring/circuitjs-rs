// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { defineConfig, type Plugin } from 'vite';

const webRoot = path.dirname(fileURLToPath(import.meta.url));

/**
 * Copy `web/pkg/` into the build output.
 *
 * `wasm-pack build crates/circuit-wasm --target web --out-dir ../../web/pkg`
 * writes the module next to this package, where `vite dev` serves it as a
 * static file. A build only emits what is imported or in `public/`, and the
 * wasm module must stay a *runtime* import so the site still builds when the
 * crate has not been compiled yet — hence this copy.
 */
function copyWasm(): Plugin {
  return {
    name: 'copy-wasm-pkg',
    apply: 'build',
    closeBundle() {
      const from = path.join(webRoot, 'pkg');
      const to = path.join(webRoot, 'dist', 'pkg');
      if (!fs.existsSync(from)) return;
      fs.cpSync(from, to, { recursive: true });
    },
  };
}

// The site is published as static files next to `pkg/` and `circuits/`, so all
// asset URLs must stay relative: an absolute '/' would break a deployment under
// a sub-path and would also break the `?ctz=` share links opened from disk.
export default defineConfig({
  base: './',
  plugins: [copyWasm()],
  build: {
    target: 'es2022',
    outDir: 'dist',
    emptyOutDir: true,
  },
  server: {
    port: 5173,
  },
  preview: {
    port: 4173,
  },
});
