<!--
  SPDX-License-Identifier: GPL-2.0-or-later
  Part of circuitjs-rs, a derivative work of CircuitJS1
  (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

  The serial console for firmware elements: what a sketch on an Arduino Uno, an
  ESP32-C3 board or a Raspberry Pi Pico has printed, and the box to answer it.

  The core hand out output a frame at a time — `takeArduinoSerial` drains — so the
  panel appends what arrived to a bounded log and the sketch's buffer stays small
  however much it prints. Uploading goes straight to the core's own loaders, so a
  sketch built with the Arduino IDE works without translation: Intel HEX for the
  Uno (`uploadArduinoHex`), a `.bin` image for the ESP32-C3 and a `.uf2` (or
  `.bin`) for the Pico (`uploadFirmwareBin`).

  The reference front-end has no equivalent: a sketch's serial output is invisible
  there, which makes every interactive sketch unobservable.
-->
<script lang="ts">
  import { onMount } from 'svelte';
  import { t } from '../lib/i18n.svelte';
  import type { Session } from '../lib/session.svelte';

  let { session }: { session: Session } = $props();

  interface Board {
    index: number;
    /** The element kind: one of `BOARD_NAMES`' keys. */
    kind: string;
    /** The firmware status line, or '' when the board has none. */
    firmware: string;
    /** What the sketch has printed, oldest first. */
    log: string;
  }

  /** Element kinds that carry firmware and a console, and what each is called. */
  const BOARD_NAMES: Record<string, string> = {
    ArduinoUno: 'Arduino Uno',
    ArduinoNano: 'Arduino Nano',
    Esp32c3DevKit: 'ESP32-C3',
    Esp32c3SuperMini: 'ESP32-C3 Super Mini',
    RaspberryPiPico: 'Raspberry Pi Pico',
  };
  const BOARD_KINDS = Object.keys(BOARD_NAMES);

  /** The ESP32-C3 boards and the Pico take binary images; the AVR boards take Intel HEX. */
  function isBinaryBoard(kind: string): boolean {
    return kind.startsWith('Esp32c3') || kind === 'RaspberryPiPico';
  }

  function boardName(board: Board): string {
    return `${BOARD_NAMES[board.kind] ?? board.kind} #${board.index}`;
  }

  /** What the upload button offers for a board: the tooltip and file types. */
  function uploadKind(kind: string): { title: string; accept: string } {
    if (kind === 'RaspberryPiPico') return { title: 'Upload firmware (.uf2)', accept: '.uf2,.bin' };
    if (kind.startsWith('Esp32c3')) return { title: 'Upload firmware (.bin)', accept: '.bin' };
    return { title: 'Upload a sketch (.hex)', accept: '.hex,.txt' };
  }

  /** Frames between full rescans of the element list. */
  const RESCAN_EVERY = 30;
  /** Characters of log kept per board: a sketch may print without bound. */
  const LOG_LIMIT = 8000;

  /**
   * What to show for what the sketch sent. The Arduino core's `println` ends a
   * line with CRLF and a console shows one line break for the two, as a
   * terminal does; a lone CR (a line overwriting itself) has nothing to
   * overwrite here, because this log only ever appends. `web/`'s console does
   * the same, so the two front-ends show a sketch the same way.
   */
  function printable(text: string): string {
    return text.replace(/\r/g, '');
  }

  let boards = $state<Board[]>([]);
  let drafts = $state<Record<number, string>>({});
  let frame = 0;
  let lastCount = -1;
  /** The log being auto-scrolled. `bind:this` sets it back to null when the panel
   *  goes away (a circuit with no board), so it is null, not undefined, then. */
  let logEl: HTMLPreElement | null = $state(null);

  function available(): boolean {
    return typeof session.sim?.takeArduinoSerial === 'function';
  }

  /** The kind of element `i`, or '' when its info does not parse. */
  function kindOf(i: number): string {
    try {
      return (JSON.parse(session.sim?.elementInfo(i) ?? '{}') as { kind?: string }).kind ?? '';
    } catch {
      return '';
    }
  }

  /** Every board in the document, with or without firmware. */
  function scan(): void {
    const sim = session.sim;
    if (sim === null) return;
    const found: Board[] = [];
    for (let i = 0; i < sim.elementCount(); i++) {
      const kind = kindOf(i);
      if (!BOARD_KINDS.includes(kind)) continue;
      // A log belongs to the board that printed it: another kind of board in
      // the same slot starts empty.
      const known = boards.find((b) => b.index === i && b.kind === kind);
      found.push({ index: i, kind, firmware: sim.arduinoFirmware?.(i) ?? '', log: known?.log ?? '' });
    }
    boards = found;
    lastCount = sim.elementCount();
  }

  /** Drain what arrived this frame, and refresh the firmware status line. */
  function refresh(): void {
    const sim = session.sim;
    if (sim?.takeArduinoSerial === undefined) return;
    let changed = false;
    const next = boards.map((b) => {
      const chunk = printable(sim.takeArduinoSerial?.(b.index) ?? '');
      const firmware = sim.arduinoFirmware?.(b.index) ?? '';
      if (chunk.length === 0 && firmware === b.firmware) return b;
      changed = true;
      return { ...b, firmware, log: (b.log + chunk).slice(-LOG_LIMIT) };
    });
    if (changed) boards = next;
  }

  function locate(board: Board): void {
    session.selectElement(board.index, false);
    session.message(boardName(board));
  }

  function send(index: number): void {
    const text = drafts[index] ?? '';
    if (text.length === 0) return;
    // A line, the way a serial monitor sends one.
    session.sim?.arduinoSerialInput?.(index, `${text}\n`);
    drafts[index] = '';
  }

  async function upload(board: Board, event: Event): Promise<void> {
    const input = event.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = ''; // so picking the same file again still fires
    if (file === undefined) return;
    const error = isBinaryBoard(board.kind)
      ? session.sim?.uploadFirmwareBin?.(board.index, new Uint8Array(await file.arrayBuffer()))
      : session.sim?.uploadArduinoHex?.(board.index, await file.text());
    if (error !== undefined && error !== null && error !== '') {
      session.message(error);
      return;
    }
    session.message(t('sketch uploaded'));
  }

  onMount(() => {
    const stop = session.onFrame(() => {
      if (!available()) return;
      frame++;
      // A rescan parses every element's info, so it runs on a timer, on a change
      // in size, and when a board's slot now holds another kind: loading a
      // circuit with an ESP32-C3 where an Uno was keeps the count, and until the
      // next rescan an upload would go to the other board's loader.
      const stale = boards.some((b) => kindOf(b.index) !== b.kind);
      if (frame % RESCAN_EVERY === 0 || boards.length === 0 || session.elements !== lastCount || stale) scan();
      else refresh();
      // Keep the newest line in sight unless the reader scrolled back.
      if (logEl !== null && logEl.scrollHeight - logEl.scrollTop - logEl.clientHeight < 24) {
        logEl.scrollTop = logEl.scrollHeight;
      }
    });
    return () => stop();
  });
</script>

{#if available() && boards.length > 0}
  <section class="console">
    <h2>{t('Serial Console')}</h2>
    {#each boards as board (board.index)}
      <div class="board">
        <div class="head">
          <button class="title" onclick={() => locate(board)} title={t('Select this element')}>
            {boardName(board)}
          </button>
          <span class="firmware">{board.firmware || t('no firmware')}</span>
        </div>
        <pre class="log" data-testid="serial-out" bind:this={logEl}>{board.log}</pre>
        <div class="row">
          <input
            class="line"
            data-testid="serial-input"
            placeholder={t('Type and press Enter')}
            bind:value={drafts[board.index]}
            onkeydown={(e) => {
              if (e.key === 'Enter') send(board.index);
            }}
          />
          <label class="upload" title={t(uploadKind(board.kind).title)}>
            {t('Upload')}
            <input
              type="file"
              accept={uploadKind(board.kind).accept}
              data-testid="serial-upload"
              onchange={(e) => upload(board, e)}
            />
          </label>
          <button onclick={() => (boards = boards.map((b) => (b.index === board.index ? { ...b, log: '' } : b)))}>
            {t('Clear')}
          </button>
        </div>
      </div>
    {/each}
  </section>
{/if}

<style>
  .console {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  h2 {
    margin: 0;
    font-size: 11px;
    font-weight: 600;
    letter-spacing: 0.04em;
    text-transform: uppercase;
    color: var(--text-faint);
  }

  .board {
    display: flex;
    flex-direction: column;
    gap: 4px;
    border-left: 2px solid var(--border-strong);
    padding-left: 6px;
  }

  .head {
    display: flex;
    justify-content: space-between;
    align-items: baseline;
    gap: 8px;
  }

  .title {
    padding: 2px 4px;
    background: none;
    border-color: transparent;
    color: var(--text-dim);
    text-align: left;
  }

  .title:hover {
    background: var(--bg-hover);
  }

  .firmware {
    font-size: 10.5px;
    color: var(--text-faint);
    font-family: var(--font-mono);
    white-space: nowrap;
  }

  .log {
    margin: 0;
    padding: 4px 6px;
    min-height: 46px;
    max-height: 180px;
    overflow-y: auto;
    background: var(--bg-input, var(--bg-panel));
    border: 1px solid var(--border);
    border-radius: 3px;
    font-family: var(--font-mono);
    font-size: 11px;
    line-height: 1.35;
    color: var(--text);
    white-space: pre-wrap;
    word-break: break-word;
  }

  .row {
    display: flex;
    gap: 4px;
    align-items: stretch;
  }

  .line {
    flex: 1;
    min-width: 0;
    font-family: var(--font-mono);
    font-size: 11px;
  }

  .upload {
    position: relative;
    display: inline-flex;
    align-items: center;
    padding: 1px 6px;
    font-size: 11px;
    border: 1px solid var(--border-strong);
    border-radius: 3px;
    cursor: pointer;
    color: var(--text-dim);
  }

  .upload input {
    position: absolute;
    inset: 0;
    opacity: 0;
    cursor: pointer;
  }
</style>
