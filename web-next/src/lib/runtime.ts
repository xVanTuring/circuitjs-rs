// SPDX-License-Identifier: GPL-2.0-or-later
// Part of circuitjs-rs, a derivative work of CircuitJS1
// (https://github.com/pfalstad/circuitjs1, Copyright (C) Paul Falstad and Iain Sharp).

import { readUrlConfig, type UrlConfig } from './config';

/**
 * The URL configuration, read once at boot.
 *
 * A module constant rather than a prop: the parameters are fixed for the life of the
 * page (a `?ctz=` fragment that arrives later comes through `hashchange`, not through
 * the query string), and the shell, the boot sequence and the menus all need them.
 */
export const urlConfig: UrlConfig = readUrlConfig();
