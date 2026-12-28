// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

/**
 * Offscreen circuit thumbnail renderer.
 *
 * Uses one dedicated `Sim` instance from the already-loaded wasm module so
 * preview rendering never disturbs the live simulation. Renders are queued
 * lazily (driven by `IntersectionObserver` in the demo browser) and cached by
 * `(theme, file)` as PNG data URLs.
 */

import { replay, TextMeasurer, viewTransform } from './renderer';
import { createPreviewSim, type SimLike } from './sim-api';

const PREVIEW_W = 280;
const PREVIEW_H = 175;
/** Microcontroller board dump types: skip stepping so thumbnails stay <2 ms. */
const BOARD_LINE = /^(?:217|231|233|240|245)\s/m;

interface Job {
  key: string;
  file: string;
  whiteBackground: boolean;
  listeners: Set<(url: string) => void>;
}

class PreviewRenderer {
  private cache = new Map<string, string>();
  private textCache = new Map<string, string>();
  private pending = new Map<string, Job>();
  private queue: Job[] = [];
  private running = false;

  private simPromise: Promise<SimLike | null> | null = null;
  private canvas: HTMLCanvasElement | null = null;
  private ctx: CanvasRenderingContext2D | null = null;
  private measurer: TextMeasurer | null = null;

  private keyOf(file: string, whiteBackground: boolean): string {
    return `${whiteBackground ? 'L' : 'D'}:${file}`;
  }

  getCached(file: string, whiteBackground: boolean): string | undefined {
    return this.cache.get(this.keyOf(file, whiteBackground));
  }

  /**
   * Request a preview data URL for `file`. Returns a cancel callback that
   * drops this subscriber (and removes the job if nobody else still wants it).
   */
  request(file: string, whiteBackground: boolean, onReady: (url: string) => void): () => void {
    const key = this.keyOf(file, whiteBackground);
    const hit = this.cache.get(key);
    if (hit !== undefined) {
      onReady(hit);
      return () => undefined;
    }

    let job = this.pending.get(key);
    if (!job) {
      job = { key, file, whiteBackground, listeners: new Set() };
      this.pending.set(key, job);
      this.queue.push(job);
    }
    job.listeners.add(onReady);
    this.pump();

    return () => {
      const current = this.pending.get(key);
      if (!current) return;
      current.listeners.delete(onReady);
      if (current.listeners.size === 0) {
        this.pending.delete(key);
      }
    };
  }

  private pump(): void {
    if (this.running) return;
    this.running = true;
    void this.drain();
  }

  private async drain(): Promise<void> {
    try {
      while (this.queue.length > 0) {
        const job = this.queue.shift()!;
        if (!this.pending.has(job.key) || job.listeners.size === 0) continue;

        const url = await this.renderOne(job.file, job.whiteBackground);
        this.pending.delete(job.key);
        if (url !== null) {
          this.cache.set(job.key, url);
          for (const fn of job.listeners) fn(url);
        }
        // Yield between thumbnails so scrolling and typing stay smooth.
        await new Promise((r) => setTimeout(r, 0));
      }
    } finally {
      this.running = false;
      if (this.queue.length > 0) this.pump();
    }
  }

  private async ensureSim(): Promise<SimLike | null> {
    if (this.simPromise === null) {
      this.simPromise = createPreviewSim();
    }
    return this.simPromise;
  }

  private async fetchCircuit(file: string): Promise<string | null> {
    const hit = this.textCache.get(file);
    if (hit !== undefined) return hit;
    try {
      const res = await fetch(new URL(`circuits/${file}`, document.baseURI));
      if (!res.ok) return null;
      const text = await res.text();
      if (this.textCache.size > 400) this.textCache.clear();
      this.textCache.set(file, text);
      return text;
    } catch {
      return null;
    }
  }

  private async renderOne(file: string, whiteBackground: boolean): Promise<string | null> {
    const sim = await this.ensureSim();
    if (sim === null) return null;

    const text = await this.fetchCircuit(file);
    if (text === null) return null;

    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    if (!this.canvas) {
      this.canvas = document.createElement('canvas');
      this.ctx = this.canvas.getContext('2d');
      this.measurer = new TextMeasurer();
    }
    const canvas = this.canvas;
    const ctx = this.ctx;
    const measurer = this.measurer;
    if (!ctx || !measurer) return null;

    const pw = Math.round(PREVIEW_W * dpr);
    const ph = Math.round(PREVIEW_H * dpr);
    if (canvas.width !== pw || canvas.height !== ph) {
      canvas.width = pw;
      canvas.height = ph;
    }

    try {
      sim.setOption('white_background', whiteBackground ? 1 : 0);
      sim.load(text);
      sim.setViewport(PREVIEW_W, PREVIEW_H);
      sim.zoomToFit();
      sim.zoom(0.88, PREVIEW_W / 2, PREVIEW_H / 2);

      // Step non-board circuits briefly so wires carry initial voltage colours.
      if (sim.elementCount() > 0 && !BOARD_LINE.test(text)) {
        sim.run(2);
      }

      ctx.setTransform(1, 0, 0, 1, 0, 0);
      ctx.fillStyle = whiteBackground ? '#ffffff' : '#000000';
      ctx.fillRect(0, 0, pw, ph);

      const ops = sim.render(measurer.measure);
      const rawTexts = sim.texts();
      const texts = rawTexts.length > 0 ? rawTexts.split('\u001f') : [];

      ctx.save();
      ctx.setTransform(...viewTransform(sim.view(), dpr));
      ctx.lineCap = 'round';
      ctx.lineJoin = 'round';
      replay(ctx, ops, texts);
      ctx.restore();

      return canvas.toDataURL('image/png');
    } catch {
      return null;
    }
  }
}

export const previewRenderer = new PreviewRenderer();
