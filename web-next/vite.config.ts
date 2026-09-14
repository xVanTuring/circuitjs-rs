// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { defineConfig, type Plugin } from 'vite';

const webRoot = path.dirname(fileURLToPath(import.meta.url));

/** The single wasm build every front-end shares (built by `wasm-pack` into `web/`). */
const wasmPkg = path.resolve(webRoot, '..', 'web', 'pkg');

const MIME: Record<string, string> = {
  '.js': 'text/javascript; charset=utf-8',
  '.mjs': 'text/javascript; charset=utf-8',
  '.wasm': 'application/wasm',
  '.json': 'application/json; charset=utf-8',
};

/**
 * Serve `../web/pkg` as `/pkg/` in dev, and copy it next to `index.html` in a build.
 *
 * The wasm module is a runtime import resolved against `document.baseURI`
 * (`pkg/circuit_wasm.js`), so dev has to answer that path from outside the project
 * root and the build has to ship it. One artifact for both front-ends means the two
 * cannot end up simulating different cores. When the crate has not been built the
 * middleware falls through and the copy is skipped: the app still builds, and says
 * so instead of guessing.
 */
function sharedWasm(): Plugin {
  return {
    name: 'shared-wasm-pkg',
    configureServer(server) {
      server.middlewares.use((req, res, next) => {
        const url = req.url ?? '';
        if (!url.startsWith('/pkg/')) {
          next();
          return;
        }
        const name = decodeURIComponent(url.slice('/pkg/'.length).split('?')[0] ?? '');
        const file = path.join(wasmPkg, name);
        if (!file.startsWith(wasmPkg) || !fs.existsSync(file) || fs.statSync(file).isDirectory()) {
          next();
          return;
        }
        res.setHeader('content-type', MIME[path.extname(file)] ?? 'application/octet-stream');
        fs.createReadStream(file).pipe(res);
      });
    },
    closeBundle() {
      if (!fs.existsSync(wasmPkg)) return;
      fs.cpSync(wasmPkg, path.join(webRoot, 'dist', 'pkg'), { recursive: true });
    },
  };
}

// Assets are addressed relatively (`base: './'`): the site must work under a
// sub-path and when a `?ctz=` link is opened straight from disk.
export default defineConfig({
  base: './',
  plugins: [svelte(), sharedWasm()],
  build: {
    target: 'es2022',
    outDir: 'dist',
    emptyOutDir: true,
  },
  server: {
    port: 5174,
  },
  preview: {
    port: 4174,
  },
});
