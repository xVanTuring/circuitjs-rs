// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

/**
 * The serial console for firmware elements.
 *
 * A sketch on the Arduino Uno element talks to the world through USART0 (on the
 * ESP32-C3 board, UART0, or its USB Serial/JTAG port once the sketch opens
 * `Serial` there; on the Raspberry Pi Pico, UART0 — `Serial1` on GP0/GP1 — or the
 * USB serial port — `Serial` — once the sketch opens it), which
 * the core captures: `takeArduinoSerial` hands
 * out what it printed since the last call and `arduinoSerialInput` feeds it
 * what the keyboard typed. Without
 * this panel those bytes have nowhere to go, which makes every interactive
 * sketch — anything past a blinking LED — unobservable in this front-end.
 *
 * The panel is a bottom bar under the canvas, one block per board in the
 * document, and it disappears entirely when there is none: an idle strip is
 * worse than no strip, because it eats circuit area for nothing. Draining a
 * frame at a time is what keeps the sketch's own output buffer small however
 * much it prints, so the log is bounded here instead (`LOG_LIMIT`).
 *
 * `web-next` has the same panel built from the same calls; the difference is
 * presentation only (Svelte component versus plain DOM).
 */

import { t } from './i18n';
import type { SimLike } from './sim-api';

/** Frames between full rescans of the element list. Boards are rare, and
 * `elementInfo` parses JSON, so this does not need to run every frame. */
const RESCAN_EVERY = 30;
/** Characters of log kept per board: a sketch may print without bound. */
const LOG_LIMIT = 8000;

interface Board {
  index: number;
  /** The element kind: `ArduinoUno`, `Esp32c3DevKit` or `Esp32c3SuperMini`. */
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

/** The wasm module's optional firmware surface; absent on an older `pkg/`. */
type ArduinoSim = SimLike & {
  takeArduinoSerial?: (index: number) => string;
  arduinoFirmware?: (index: number) => string;
  arduinoSerialInput?: (index: number, text: string) => void;
  uploadArduinoHex?: (index: number, hex: string) => string | undefined | null;
  uploadFirmwareBin?: (index: number, bytes: Uint8Array) => string | undefined | null;
};

/**
 * What to show for what the sketch sent. The Arduino core's `println` ends a
 * line with CRLF and a console shows one line break for the two, as a terminal
 * does; a lone CR (a line overwriting itself) has nothing to overwrite here,
 * because this log only ever appends.
 */
function printable(text: string): string {
  return text.replace(/\r/g, '');
}

export class SerialConsole {
  /** The element to mount, or null when this build's `Sim` has no Arduino API. */
  readonly element: HTMLElement | null;

  private readonly panel = document.createElement('div');
  private boards: Board[] = [];
  private drafts = new Map<number, string>();
  private frame = 0;
  private lastCount = -1;
  /** The live text nodes of each board's block: see `drain`. */
  private views = new Map<number, { firmware: HTMLElement; log: HTMLPreElement }>();
  /** Set when the panel's own height changed in the frame just refreshed. */
  private grew = false;

  constructor(private sim: SimLike) {
    const available = typeof (sim as ArduinoSim).takeArduinoSerial === 'function';
    this.panel.className = 'console-panel';
    this.panel.hidden = true;
    this.element = available ? this.panel : null;
  }

  /**
   * Forget everything, because the document changed underneath: element
   * indices are positions in the list, and a new circuit means new ones. The
   * old log belongs to elements that no longer exist, and a sketch that is
   * still running would otherwise have its output appended to the wrong board.
   */
  reset(): void {
    this.boards = [];
    this.drafts.clear();
    this.views.clear();
    this.lastCount = -1;
    this.panel.textContent = '';
    this.panel.hidden = true;
  }

  /**
   * Drain what the sketches printed this frame and refresh the status lines.
   * Returns true when the panel's own height changed, which is the caller's
   * cue to re-fit the circuit: a bar that appears takes canvas away.
   */
  refresh(): boolean {
    const arduino = this.sim as ArduinoSim;
    if (arduino.takeArduinoSerial === undefined) return false;

    this.frame++;
    // A rescan parses `elementInfo` for every element, so it runs on a timer —
    // except when the document changed size, which is what loading a circuit
    // does and what has to bring the panel up in the same frame. `reset` parks
    // `lastCount` at -1 so a load that keeps the count also rescans.
    const rescan = this.frame % RESCAN_EVERY === 0 || this.sim.elementCount() !== this.lastCount;
    if (rescan) this.scan(arduino);
    else this.drain(arduino);

    const grew = this.grew;
    this.grew = false;
    return grew;
  }

  /** Read this frame's output into the logs, touching only what changed. */
  private drain(arduino: ArduinoSim): void {
    let scrolled = false;
    for (const board of this.boards) {
      const chunk = printable(arduino.takeArduinoSerial?.(board.index) ?? '');
      const firmware = arduino.arduinoFirmware?.(board.index) ?? '';
      if (chunk.length === 0 && firmware === board.firmware) continue;
      board.log = (board.log + chunk).slice(-LOG_LIMIT);
      board.firmware = firmware;
      // Written in place, never rebuilt: the input box below the log has to
      // keep the caret and the focus it has while a sketch is printing.
      const view = this.views.get(board.index);
      if (view) {
        view.log.textContent = board.log;
        view.firmware.textContent = firmware || t('no firmware');
        scrolled = true;
      }
    }
    if (scrolled) this.scrollToEnd();
  }

  /** Rebuild the board list, keeping the logs of boards that are still there. */
  private scan(arduino: ArduinoSim): void {
    const found: Board[] = [];
    const count = this.sim.elementCount();
    for (let i = 0; i < count; i++) {
      let kind = '';
      try {
        kind = (JSON.parse(this.sim.elementInfo(i)) as { kind?: string }).kind ?? '';
      } catch {
        continue; // not a well-formed element line: not a board either
      }
      if (!BOARD_KINDS.includes(kind)) continue;
      found.push({
        index: i,
        kind,
        firmware: arduino.arduinoFirmware?.(i) ?? '',
        log: this.boards.find((b) => b.index === i)?.log ?? '',
      });
    }
    this.lastCount = count;
    const same =
      found.length === this.boards.length &&
      found.every((b, i) => b.index === this.boards[i].index && b.kind === this.boards[i].kind);
    this.boards = found;
    if (same) {
      // The same boards, in the same places: only their status lines can have
      // moved, and those are single lines of text.
      for (const board of this.boards) {
        const view = this.views.get(board.index);
        if (view) view.firmware.textContent = board.firmware || t('no firmware');
      }
      return;
    }
    this.render();
  }

  private render(): void {
    const wanted = this.boards.length > 0;
    if (wanted === this.panel.hidden) this.grew = true;
    this.panel.hidden = !wanted;
    this.panel.textContent = '';
    this.views.clear();
    for (const board of this.boards) this.panel.appendChild(this.buildBoard(board));
  }

  private buildBoard(board: Board): HTMLElement {
    const block = document.createElement('section');
    block.className = 'console-board';
    block.dataset.index = String(board.index);

    const head = document.createElement('div');
    head.className = 'console-head';
    const title = document.createElement('button');
    title.type = 'button';
    title.className = 'console-title';
    title.textContent = boardName(board);
    title.title = t('Select this element');
    title.addEventListener('click', () => {
      // The board follows the selection, the way clicking an element does.
      const select = (this.sim as SimLike & { selectElement?: (i: number, add: boolean) => void })
        .selectElement;
      select?.call(this.sim, board.index, false);
    });
    const firmware = document.createElement('span');
    firmware.className = 'console-firmware';
    firmware.textContent = board.firmware || t('no firmware');
    head.append(title, firmware);

    const log = document.createElement('pre');
    log.className = 'console-log';
    log.dataset.testid = 'serial-out';
    log.textContent = board.log;

    const row = document.createElement('div');
    row.className = 'console-row';
    const input = document.createElement('input');
    input.type = 'text';
    input.className = 'console-line';
    input.dataset.testid = 'serial-input';
    input.placeholder = t('Type and press Enter');
    input.value = this.drafts.get(board.index) ?? '';
    input.addEventListener('input', () => this.drafts.set(board.index, input.value));
    input.addEventListener('keydown', (event) => {
      if (event.key !== 'Enter') return;
      this.send(board.index);
      input.value = '';
    });
    const upload = document.createElement('label');
    upload.className = 'console-button';
    upload.textContent = t('Upload');
    const offer = uploadKind(board.kind);
    upload.title = t(offer.title);
    const file = document.createElement('input');
    file.type = 'file';
    file.accept = offer.accept;
    file.dataset.testid = 'serial-upload';
    file.addEventListener('change', () => void this.upload(board.index, file));
    upload.appendChild(file);
    const clear = document.createElement('button');
    clear.type = 'button';
    clear.className = 'console-button';
    clear.textContent = t('Clear');
    clear.addEventListener('click', () => {
      const found = this.boards.find((b) => b.index === board.index);
      if (found) found.log = '';
      log.textContent = '';
    });
    row.append(input, upload, clear);

    block.append(head, log, row);
    this.views.set(board.index, { firmware, log });
    return block;
  }

  private send(index: number): void {
    const text = this.drafts.get(index) ?? '';
    if (text.length === 0) return;
    // A line, the way a serial monitor sends one.
    (this.sim as ArduinoSim).arduinoSerialInput?.(index, `${text}\n`);
    this.drafts.set(index, '');
  }

  private async upload(index: number, input: HTMLInputElement): Promise<void> {
    const file = input.files?.[0];
    input.value = ''; // so picking the same file again still fires
    if (file === undefined) return;
    const sim = this.sim as ArduinoSim;
    const kind = this.boards.find((b) => b.index === index)?.kind ?? '';
    const error = isBinaryBoard(kind)
      ? sim.uploadFirmwareBin?.(index, new Uint8Array(await file.arrayBuffer()))
      : sim.uploadArduinoHex?.(index, await file.text());
    if (error !== undefined && error !== null && error !== '') {
      this.error(index, String(error));
      return;
    }
    const board = this.boards.find((b) => b.index === index);
    if (board) {
      board.firmware = (this.sim as ArduinoSim).arduinoFirmware?.(index) ?? board.firmware;
      const view = this.views.get(index);
      if (view) view.firmware.textContent = board.firmware || t('no firmware');
    }
  }

  /** Show a failure in the board's own log: the panel is where the user looks. */
  private error(index: number, message: string): void {
    const board = this.boards.find((b) => b.index === index);
    if (!board) return;
    board.log = `${board.log}${message}\n`;
    const view = this.views.get(index);
    if (view) view.log.textContent = board.log;
  }

  /** Keep the newest line in sight unless the reader scrolled back. */
  private scrollToEnd(): void {
    for (const { log } of this.views.values()) {
      if (log.scrollHeight - log.scrollTop - log.clientHeight < 24) {
        log.scrollTop = log.scrollHeight;
      }
    }
  }
}
