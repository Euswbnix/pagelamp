// The app's window, reached in three ways with the same words:
//   Cdp    Windows' WebView2 (and Chrome, for the mock), through the debugging port
//   Driver Linux's WebKitGTK, through WebKitWebDriver
//   Ax     macOS, through the accessibility interface (ax.swift), as a screen reader
// text(), press(name), link(name), pick(name, option), enter(field, value), on(name) (a box or switch), shot(file)
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';

export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
export const until = async (what, fn, ms = 20000) => {
  // On the clock that nobody can set: this walk sets the other one, and a wait on it ends at once.
  const end = performance.now() + ms; let last;
  while (performance.now() < end) { try { const v = await fn(); if (v) return v; } catch (e) { last = e; } await sleep(250); }
  throw new Error(`timed out: ${what} ${last?.message ?? ''}`);
};

/** In the page: what can be pressed, by its accessible name; in an open dialog, only what it has. */
const FIND = `(want, roles) => {
  const words = (e) => (e?.innerText ?? '').replace(/\\s+/g, ' ').trim();
  const name = (e) => {
    const by = e.getAttribute('aria-labelledby');
    return (e.getAttribute('aria-label') || (by && by.split(' ').map((i) => words(document.getElementById(i))).join(' ')) || (e.id && words(document.querySelector('label[for="' + CSS.escape(e.id) + '"]'))) || words(e) || '').trim();
  };
  const dialogs = [...document.querySelectorAll('[role=dialog],[role=alertdialog],[role=listbox]')].filter((e) => e.getClientRects().length);
  const root = dialogs.at(-1) ?? document;
  const all = [...root.querySelectorAll(roles)].filter((e) => e.getClientRects().length && !e.disabled && e.getAttribute('aria-disabled') !== 'true');
  const re = want.startsWith('/') ? new RegExp(want.slice(1, -1)) : null;
  return all.find((e) => { const n = name(e); return re ? re.test(n) : n === want; }) ?? null;
}`;
const ANY = 'button,a,[role=button],[role=tab],[role=checkbox],[role=switch],[role=combobox],[role=option]';
const FIELD = 'input:not([type=checkbox]),textarea';
const AT = (want, roles) => `(() => { const e = (${FIND})(${JSON.stringify(want)}, ${JSON.stringify(roles)}); if (!e) return null;
  e.scrollIntoView({ block: 'center' }); const r = e.getBoundingClientRect(), x = r.x + Math.min(r.width / 2, 200), y = r.y + r.height / 2, top = document.elementFromPoint(x, y);
  return top && (e.contains(top) || top.contains(e)) ? { x, y } : null; })()`;
const STATE = (want) => `(() => { const e = (${FIND})(${JSON.stringify(want)}, '[role=checkbox],[role=switch]'); return e ? e.getAttribute('aria-checked') === 'true' : null; })()`;

/** What Cdp and Driver share: `js`, `click(at)`, `keys(text)`. */
class Web {
  text() { return this.js('document.body.innerText'); }
  async press(want) { const at = await until(`"${want}"`, () => this.js(AT(want, ANY))); await this.click(at); await sleep(400); }
  async link(want) { const at = await until(`link "${want}"`, () => this.js(AT(want, 'a'))); await this.click(at); await sleep(400); }
  async pick(want, option) { await this.press(want); await this.press(option); }
  async enter(want, value) {
    const at = await until(`field "${want}"`, () => this.js(AT(want, FIELD))); await this.click(at);
    await this.js('document.activeElement.select()'); await this.keys(value); await sleep(200);
  }
  on(want) { return until(`box "${want}"`, async () => { const v = await this.js(STATE(want)); return v === null ? null : { v }; }).then(({ v }) => v); }
}

export class Cdp extends Web {
  static async open(port, match = 'tauri') {
    const t = await until('the window', async () => (await (await fetch(`http://127.0.0.1:${port}/json`)).json()).find((x) => x.type === 'page' && x.url.includes(match)), 60000);
    const p = new Cdp(); p.ws = new WebSocket(t.webSocketDebuggerUrl); p.n = 0; p.wait = new Map();
    p.ws.onmessage = (m) => { const d = JSON.parse(m.data); p.wait.get(d.id)?.(d); };
    await new Promise((ok, no) => { p.ws.onopen = ok; p.ws.onerror = no; });
    return p;
  }
  ask(method, params = {}) { const id = ++this.n; return new Promise((ok, no) => { const t = setTimeout(() => no(new Error(`no answer: ${method}`)), 15000); this.wait.set(id, (d) => { clearTimeout(t); ok(d.result ?? d); }); this.ws.send(JSON.stringify({ id, method, params })); }); }
  async js(expression) { const r = await this.ask('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true }); if (r.exceptionDetails) throw new Error(JSON.stringify(r.exceptionDetails).slice(0, 400)); return r.result.value; }
  async click(at) { for (const type of ['mouseMoved', 'mousePressed', 'mouseReleased']) await this.ask('Input.dispatchMouseEvent', { type, ...at, button: type === 'mouseMoved' ? 'none' : 'left', clickCount: type === 'mouseMoved' ? 0 : 1 }); }
  keys(text) { return this.ask('Input.insertText', { text }); }
  async shot(file) { const r = await this.ask('Page.captureScreenshot', { format: 'png' }); fs.writeFileSync(file, Buffer.from(r.data, 'base64')); }
  close() { this.ws.close(); }
}

export class Driver extends Web {
  static async open(base, binary) {
    const p = new Driver(); p.base = base;
    const s = await p.call('POST', '/session', { capabilities: { alwaysMatch: { 'webkitgtk:browserOptions': { binary, args: [] } } } });
    p.id = s.sessionId; return p;
  }
  async call(method, at, body) { const r = await fetch(this.base + at, { method, headers: { 'content-type': 'application/json' }, body: body ? JSON.stringify(body) : undefined }); const d = await r.json(); if (!r.ok) throw new Error(JSON.stringify(d.value).slice(0, 400)); return d.value; }
  on_(at, body, method = 'POST') { return this.call(method, `/session/${this.id}${at}`, body); }
  js(expression) { return this.on_('/execute/sync', { script: `return (${expression})`, args: [] }); }
  async click({ x, y }) { await this.on_('/actions', { actions: [{ type: 'pointer', id: 'mouse', parameters: { pointerType: 'mouse' }, actions: [{ type: 'pointerMove', duration: 0, x: Math.round(x), y: Math.round(y) }, { type: 'pointerDown', button: 0 }, { type: 'pointerUp', button: 0 }] }] }); }
  async keys(text) { await this.on_('/actions', { actions: [{ type: 'key', id: 'keys', actions: [...text].flatMap((value) => [{ type: 'keyDown', value }, { type: 'keyUp', value }]) }] }); }
  async shot(file) { fs.writeFileSync(file, Buffer.from(await this.on_('/screenshot', undefined, 'GET'), 'base64')); }
  /** Ends the app too. */
  close() { return this.call('DELETE', `/session/${this.id}`); }
}

export class Ax {
  constructor(helper, pid) { this.helper = helper; this.pid = String(pid); }
  run(...args) { const r = spawnSync(this.helper, args, { encoding: 'utf8', timeout: 60000 }); return { code: r.status, out: (r.stdout ?? '').trim() }; }
  items() { return JSON.parse(this.run('read', this.pid).out); }
  async text() { return this.items().map((i) => (i.value && i.value !== i.label ? `${i.label}\n${i.value}` : i.label)).join('\n'); }
  async press(want, roles = /Button|Link|CheckBox|PopUp/) {
    let name = want;
    if (want.startsWith('/')) { const re = new RegExp(want.slice(1, -1)); name = (await until(want, () => this.items().find((i) => roles.test(i.role) && re.test(i.label)))).label; }
    let said = ''; await until(`"${want}"`, () => { const r = this.run('press', this.pid, name, ...(roles.source === 'Link' ? ['AXLink'] : [])); said = r.out; return r.code === 0; }).catch((e) => { throw new Error(`${e.message} (${said})`); }); await sleep(700);
  }
  link(want) { return this.press(want, /Link/); }
  async on(want) { const r = this.run('value', this.pid, want); if (r.code) throw new Error(`"${want}": ${r.out}`); return r.out === '1'; }
  async shot(file) { spawnSync('/usr/sbin/screencapture', ['-x', file]); }
  close() { this.run('quit', this.pid); }
}
