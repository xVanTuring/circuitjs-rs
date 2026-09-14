// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).
//
// LZString, (c) 2013 pieroxy, MIT licence. This is a TypeScript restatement of
// the reference algorithm (lz-string 1.4.4). The bit layout is the algorithm's
// defining feature: CircuitJS1 ships the same code as
// `war/lz-string.min.js`, and the simulator's `?ctz=` links are exchanged
// between the two implementations, so any deviation here would silently break
// every shared link rather than fail loudly.

const BASE64_ALPHABET = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/=';
const URI_SAFE_ALPHABET = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+-$';

const reverseCache = new Map<string, Map<string, number>>();

function reverseAlphabet(alphabet: string): Map<string, number> {
  let rev = reverseCache.get(alphabet);
  if (!rev) {
    rev = new Map();
    for (let i = 0; i < alphabet.length; i++) rev.set(alphabet.charAt(i), i);
    reverseCache.set(alphabet, rev);
  }
  return rev;
}

function baseValue(alphabet: string, ch: string): number {
  return reverseAlphabet(alphabet).get(ch) ?? 0;
}

/** Streaming bit reader used by the decoder. */
class BitReader {
  private val: number;
  private position: number;
  private index = 1;

  constructor(
    private length: number,
    private resetValue: number,
    private next: (index: number) => number,
  ) {
    this.val = next(0);
    this.position = resetValue;
  }

  /** Reads `count` bits, least-significant first — the reference's order. */
  read(count: number): number {
    let bits = 0;
    let power = 1;
    const maxpower = 1 << count;
    while (power !== maxpower) {
      const resb = this.val & this.position;
      this.position >>= 1;
      if (this.position === 0) {
        this.position = this.resetValue;
        this.val = this.next(this.index++);
      }
      bits |= (resb > 0 ? 1 : 0) * power;
      power <<= 1;
    }
    return bits;
  }

  get exhausted(): boolean {
    return this.index > this.length;
  }
}

function compressWith(
  uncompressed: string | null | undefined,
  bitsPerChar: number,
  getCharFromInt: (v: number) => string,
): string {
  if (uncompressed == null) return '';
  const dictionary = new Map<string, number>();
  const toCreate = new Map<string, boolean>();
  let enlargeIn = 2;
  let dictSize = 3;
  let numBits = 2;
  const data: string[] = [];
  let dataVal = 0;
  let dataPosition = 0;

  const push = (bit: number): void => {
    dataVal = (dataVal << 1) | bit;
    if (dataPosition === bitsPerChar - 1) {
      dataPosition = 0;
      data.push(getCharFromInt(dataVal));
      dataVal = 0;
    } else {
      dataPosition++;
    }
  };

  const emit = (value: number, width: number): void => {
    let v = value;
    for (let i = 0; i < width; i++) {
      push(v & 1);
      v >>= 1;
    }
  };

  // The marker is `numBits` wide: 0 for an 8-bit code, 1 for a 16-bit one.
  const emitLiteralBits = (w: string): void => {
    if (w.charCodeAt(0) < 256) {
      emit(0, numBits);
      emit(w.charCodeAt(0), 8);
    } else {
      emit(1, numBits);
      emit(w.charCodeAt(0), 16);
    }
  };

  // NB: a literal is charged *twice* against `enlargeIn` — once in its own
  // branch and once by the caller's shared bump, exactly as the reference
  // implementation does. The decoder's width schedule depends on this, so
  // "fixing" the apparent duplication would produce an incompatible stream.
  const bump = (): void => {
    if (--enlargeIn === 0) {
      enlargeIn = 1 << numBits;
      numBits++;
    }
  };

  let w = '';
  for (let ii = 0; ii < uncompressed.length; ii++) {
    const c = uncompressed.charAt(ii);
    if (!dictionary.has(c)) {
      dictionary.set(c, dictSize++);
      toCreate.set(c, true);
    }
    const wc = w + c;
    if (dictionary.has(wc)) {
      w = wc;
      continue;
    }
    if (toCreate.has(w)) {
      emitLiteralBits(w);
      bump();
      toCreate.delete(w);
    } else {
      emit(dictionary.get(w)!, numBits);
    }
    bump();
    dictionary.set(wc, dictSize++);
    w = String(c);
  }

  if (w !== '') {
    if (toCreate.has(w)) {
      emitLiteralBits(w);
      bump();
      toCreate.delete(w);
    } else {
      emit(dictionary.get(w)!, numBits);
    }
    bump();
  }

  // End-of-stream marker.
  emit(2, numBits);
  // Flush to a character boundary.
  for (;;) {
    dataVal <<= 1;
    if (dataPosition === bitsPerChar - 1) {
      data.push(getCharFromInt(dataVal));
      break;
    }
    dataPosition++;
  }
  return data.join('');
}

function decompressWith(
  length: number,
  resetValue: number,
  getNextValue: (index: number) => number,
): string | null {
  if (length === 0) return '';
  let dictionary: (string | number)[] = [0, 1, 2];
  let enlargeIn = 4;
  let dictSize = 4;
  let numBits = 3;
  let w = '';
  const result: string[] = [];
  const reader = new BitReader(length, resetValue, getNextValue);

  const next = reader.read(2);
  let first: string;
  switch (next) {
    case 0:
      first = String.fromCharCode(reader.read(8));
      break;
    case 1:
      first = String.fromCharCode(reader.read(16));
      break;
    case 2:
      return '';
    default:
      // The encoder always starts with a literal marker (0 or 1), so a leading
      // `3` means the input is not an lz-string stream.
      return null;
  }
  dictionary[3] = first;
  w = first;
  result.push(first);

  for (;;) {
    if (reader.exhausted) return '';
    let c = reader.read(numBits);
    switch (c) {
      case 0:
        dictionary[dictSize++] = String.fromCharCode(reader.read(8));
        c = dictSize - 1;
        enlargeIn--;
        break;
      case 1:
        dictionary[dictSize++] = String.fromCharCode(reader.read(16));
        c = dictSize - 1;
        enlargeIn--;
        break;
      case 2:
        return result.join('');
    }
    if (enlargeIn === 0) {
      enlargeIn = 1 << numBits;
      numBits++;
    }

    let entry: string;
    const dictEntry = dictionary[c];
    if (typeof dictEntry === 'string') {
      entry = dictEntry;
    } else if (c === dictSize) {
      entry = w + w.charAt(0);
    } else {
      return null;
    }
    result.push(entry);
    dictionary[dictSize++] = w + entry.charAt(0);
    enlargeIn--;
    w = entry;
    if (enlargeIn === 0) {
      enlargeIn = 1 << numBits;
      numBits++;
    }
  }
}

/** The form CircuitJS1 puts in `?ctz=`. */
export function compressToEncodedURIComponent(input: string): string {
  if (input == null) return '';
  return compressWith(input, 6, (v) => URI_SAFE_ALPHABET.charAt(v));
}

export function decompressFromEncodedURIComponent(input: string): string | null {
  if (input == null) return '';
  if (input === '') return null;
  const s = input.replace(/ /g, '+');
  return decompressWith(s.length, 32, (i) => baseValue(URI_SAFE_ALPHABET, s.charAt(i)));
}

export function compressToBase64(input: string): string {
  if (input == null) return '';
  const out = compressWith(input, 6, (v) => BASE64_ALPHABET.charAt(v));
  switch (out.length % 4) {
    default:
    case 0:
      return out;
    case 1:
      return out + '===';
    case 2:
      return out + '==';
    case 3:
      return out + '=';
  }
}

export function decompressFromBase64(input: string): string | null {
  if (input == null) return '';
  if (input === '') return null;
  return decompressWith(input.length, 32, (i) => baseValue(BASE64_ALPHABET, input.charAt(i)));
}

/** Raw UTF-16 form (`LZString.compress`/`decompress`). */
export function compress(input: string): string {
  if (input == null) return '';
  return compressWith(input, 16, (v) => String.fromCharCode(v));
}

export function decompress(input: string): string | null {
  if (input == null) return '';
  if (input === '') return null;
  // `LZString.decompress` resets at 1 << 15, not 1 << 4: the raw form packs 16
  // bits per character.
  return decompressWith(input.length, 32768, (i) => input.charCodeAt(i));
}

/** Kept as a namespace so existing `LZString.decompressFromEncodedURIComponent` call sites read the same. */
export const LZString = {
  compress,
  decompress,
  compressToBase64,
  decompressFromBase64,
  compressToEncodedURIComponent,
  decompressFromEncodedURIComponent,
};
