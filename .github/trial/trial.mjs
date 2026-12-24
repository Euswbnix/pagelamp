// The trial of the reminders in a signed test build whose reminders screens are on (0.3.0-beta.1.k):
// does a notification arrive, what does the system ask, what is seen after a refusal; the tray, closing,
// the hidden start of the login item. Made-up courses and a stand-in calendar; no Canvas, no model.
//   SYSTEM=windows|macos|linux   ANSWER=allow|refuse|none (macOS: what the student answers)
// "DIFF" is a finding. What a system shows is written down as it comes ("seen"), with pictures.
import { spawn, spawnSync } from 'node:child_process';
import { DatabaseSync } from 'node:sqlite';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { Ax, Cdp, Driver, sleep, until } from './page.mjs';

const { SYSTEM, BUILD, ANSWER = 'allow' } = process.env, MAC = SYSTEM === 'macos', WIN = SYSTEM === 'windows', LINUX = SYSTEM === 'linux', GNOME = LINUX && ANSWER.startsWith('gnome'), QUIET = process.env.QUIET === '1', NEXT = process.env.NEXT ?? '', TRY = Number(BUILD.match(/^0[.]3[.]0-beta[.]1[.](\d+)$/)?.[1] ?? 99), CARD = TRY >= 2, CLICKS = TRY >= 3, OLD = '0.3.0-beta.1'; // CARD: from 0.3.0-beta.1.2 on, with the card for what may not have been seen
if (process.env.GITHUB_ACTIONS !== 'true') throw new Error('only on a throwaway runner');
const work = path.resolve('work'), out = path.join(work, 'out'); fs.mkdirSync(out, { recursive: true });
const lines = []; let bad = 0;
const log = (...a) => { const s = a.join(' '); lines.push(s); console.log(s); fs.writeFileSync(path.join(out, 'report.txt'), lines.join('\n')); };
const check = (what, ok, detail = '') => { if (!ok) bad++; log(ok ? 'ok   ' : 'DIFF ', what, ok ? '' : String(detail).replace(/\s+/g, ' ').slice(0, 1200)); return ok; };
const run = (cmd, ...args) => { const r = spawnSync(cmd, args, { encoding: 'utf8', timeout: 60000 }); return { code: r.status, out: (r.stdout ?? '').trim(), all: `${r.stdout ?? ''}${r.stderr ?? ''}`.trim() }; };
const pwsh = (code) => run('pwsh', '-NoProfile', '-Command', code).out;

// ----- the program
const LOCAL = process.env.LOCALAPPDATA ?? '', HOME = os.homedir();
let PROGRAM = { windows: path.join(LOCAL, 'PageLamp', 'pagelamp.exe'), macos: '/Applications/PageLamp.app/Contents/MacOS/pagelamp', linux: '/usr/bin/pagelamp' }[SYSTEM];
let APP = { windows: path.join(LOCAL, 'PageLamp', 'pagelamp-desktop.exe'), macos: '/Applications/PageLamp.app', linux: '/usr/bin/pagelamp-desktop' }[SYSTEM];
// ANSWER=image: not installed yet, opened from the mounted disk image (ci.yml leaves it there).
if (MAC && ANSWER === 'image') { APP = path.join(work, 'image', 'PageLamp.app'); PROGRAM = `${APP}/Contents/MacOS/pagelamp`; }
const MAIN = MAC ? `${APP}/Contents/MacOS/pagelamp-desktop` : APP;
const cli = (...args) => run(PROGRAM, ...args).all;
const pids = () => (WIN ? run('tasklist', '/fi', 'imagename eq pagelamp-desktop.exe', '/fo', 'csv', '/nh').out.split('\n').filter((l) => l.startsWith('"pagelamp')).map((l) => l.split('","')[1])
  : run('pgrep', ...(LINUX ? ['-f', '^/usr/bin/pagelamp-desktop'] : ['-x', 'pagelamp-desktop'])).out.split('\n').filter(Boolean));
const PORT = 9333, ax = (...args) => run(path.join(work, 'ax'), ...args);
let p;
const attach = async () => { p = WIN ? await Cdp.open(PORT) : new Ax(path.join(work, 'ax'), pids()[0]); return p; };
/** Started, and its page is there (What's new too, if it comes). */
const start0 = async () => {
  if (WIN) spawn(APP, [], { detached: true, stdio: 'ignore' }).unref();
  if (MAC) { run('/usr/bin/open', APP); await until('the app', () => pids().length, 60000); }
  if (LINUX) p = await Driver.open('http://127.0.0.1:4444', APP); else await attach();
  await until('its text', async () => /Settings|What's new in/.test(await p.text()), 60000); await sleep(2500);
};
const start = async () => {
  await start0();
  if (/What's new in/.test(await p.text())) { log('     What\'s new:', (await p.text()).match(/Since version[^\n]*|Reminders\n[^\n]*/g)?.join(' · ')); await p.press('Got it'); }
};
const quit = async () => { if (MAC) ax('quit', pids()[0]); else if (LINUX) await p.close(); else run('taskkill', '/f', '/im', 'pagelamp-desktop.exe'); await until('the app to quit', () => !pids().length, 20000); if (WIN) { run('taskkill', '/f', '/im', 'msedgewebview2.exe'); await sleep(1500); } };
/** Its windows on the screen that a student would call one. */
const windows = () => MAC ? JSON.parse(ax('windows').out).filter((w) => pids().includes(String(w.pid)) && w.layer === 0 && w.width >= 600)
  : LINUX ? run('xdotool', 'search', '--onlyvisible', '--name', '^PageLamp$').out.split('\n').filter(Boolean).filter((w) => !/mutter-x11-frames/i.test(run('xdotool', 'getwindowclassname', w).out)).slice(0, GNOME ? 1 : 9)
  : JSON.parse(pwsh(`& '${path.join(work, 'windows.ps1')}'`) || '[]');
if (WIN) fs.writeFileSync(path.join(work, 'windows.ps1'), `param([string]$Send)
Add-Type @'
using System; using System.Collections.Generic; using System.Runtime.InteropServices; using System.Text;
public static class W { delegate bool Each(IntPtr h, IntPtr l); [StructLayout(LayoutKind.Sequential)] struct R { public int L, T, Ri, B; }
  [DllImport("user32.dll")] static extern bool EnumWindows(Each e, IntPtr l); [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h, StringBuilder s, int n); [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out R r); [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
  public static List<string> Of(uint of, bool close) { var all = new List<string>(); EnumWindows((h, l) => { uint q; GetWindowThreadProcessId(h, out q); if (q != of || !IsWindowVisible(h)) return true; var s = new StringBuilder(300); GetWindowTextW(h, s, 300); R r; GetWindowRect(h, out r);
    if (s.ToString() == "PageLamp" && r.Ri - r.L >= 600) { all.Add(s + " " + (r.Ri - r.L) + "x" + (r.B - r.T)); if (close) PostMessageW(h, 0x10, IntPtr.Zero, IntPtr.Zero); } return true; }, IntPtr.Zero); return all; } }
'@
$all = @(Get-Process pagelamp-desktop -ErrorAction SilentlyContinue | ForEach-Object { [W]::Of($_.Id, $Send -eq 'close') })
ConvertTo-Json -Compress -InputObject @($all | Where-Object { $_ })`);
/** As the student does it: the window's own button to close it. */
const close = () => { if (WIN) pwsh(`& '${path.join(work, 'windows.ps1')}' -Send close`); if (MAC) ax('close', pids()[0]); if (LINUX) { const [w] = windows(); run('xdotool', 'windowactivate', '--sync', w); run('xdotool', 'key', 'alt+F4'); } };
const picture = (name) => { const f = path.join(out, `${name}.png`); if (MAC) run('/usr/sbin/screencapture', '-x', f); if (LINUX) run('scrot', '-o', f);
  if (WIN) pwsh(`Add-Type -AssemblyName System.Windows.Forms,System.Drawing; $b=[System.Windows.Forms.SystemInformation]::VirtualScreen; $i=New-Object System.Drawing.Bitmap $b.Width,$b.Height; [System.Drawing.Graphics]::FromImage($i).CopyFromScreen($b.Location,[System.Drawing.Point]::Empty,$b.Size); $i.Save('${f.replaceAll('\\', '/')}')`); };

// ----- what the system has of our notifications
const center = () => run('pgrep', '-x', 'NotificationCenter').out.split('\n')[0];
/** The words of every notification of ours that the system knows of. */
const system = () => {
  if (MAC) return ax('tree', center()).out;
  // GNOME shows them itself: what goes over the bus is written down by dbus-monitor (ci.yml).
  if (GNOME) { const all = fs.existsSync(path.join(out, 'bus.txt')) ? fs.readFileSync(path.join(out, 'bus.txt'), 'utf8') : ''; return all.split(/^method call /m).filter((m) => m.includes('member=Notify')).map((m) => { const s = [...m.matchAll(/^   string "(.*)"$/gm)].map((x) => x[1]); return `${s[0]}: ${s[2]} / ${s[3]}`; }).join('\n'); }
  if (LINUX) return JSON.stringify(JSON.parse(run('dunstctl', 'history').out || '{"data":[[]]}').data[0].map((n) => `${n.appname?.data}: ${n.summary?.data} / ${n.body?.data}`)) + ` shown now: ${run('dunstctl', 'count').out.replaceAll('\n', ' ')}`;
  const at = path.join(LOCAL, 'Microsoft', 'Windows', 'Notifications'); for (const f of ['wpndatabase.db', 'wpndatabase.db-wal', 'wpndatabase.db-shm']) try { fs.copyFileSync(path.join(at, f), path.join(work, f)); } catch { /* not there */ }
  try { const db = new DatabaseSync(path.join(work, 'wpndatabase.db')); const all = db.prepare("SELECT h.PrimaryId AS id, n.Type AS type, CAST(n.Payload AS TEXT) AS payload FROM Notification n JOIN NotificationHandler h ON h.RecordId = n.HandlerId").all(); db.close(); return all.filter((n) => /pagelamp/i.test(n.id)).map((n) => `${n.id} ${n.type}: ${[...n.payload.matchAll(/<text[^>]*>([^<]*)/g)].map((m) => m[1]).join(' / ')}`).join('\n'); } catch (e) { return `(no database: ${e.message})`; }
};
/** Looks for `words` for some seconds, with pictures; writes down what is there. */
const look = async (name, words, ms = 15000) => {
  const t0 = performance.now(); let found = null, last = '';
  for (let i = 0; performance.now() - t0 < ms; i++) { last = system(); if (i < 3 || (!found && words.test(last))) picture(`${name}-${i}`); if (words.test(last)) { found = ((performance.now() - t0) / 1000).toFixed(1); for (const more of ['a', 'b', 'c']) { await sleep(900); picture(`${name}-seen-${more}`); } break; } await sleep(700); }
  log(`     ${name}: ${found ? `there after ${found} s` : 'not there'}\n${last.split('\n').slice(0, 45).map((l) => `       ${l}`).join('\n').slice(0, 5000)}`); return !!found;
};

// ----- the steps
const SWITCH = 'Keep PageLamp in the tray and start it at login';
const LOGIN = { macos: path.join(HOME, 'Library', 'LaunchAgents', 'dev.pagelamp.desktop.plist'), linux: path.join(HOME, '.config', 'autostart', 'PageLamp.desktop') }[SYSTEM];
const loginItem = () => (WIN ? pwsh("(Get-ItemProperty 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Run' -ErrorAction SilentlyContinue).PageLamp") : fs.existsSync(LOGIN) ? fs.readFileSync(LOGIN, 'utf8').replace(/\s+/g, ' ') : '');
/** What PageLamp stores of the reminders that may not have been seen. */
const stored = () => { const at = JSON.parse(cli('--json', 'status')).data_dir; try { const db = new DatabaseSync(path.join(at, 'pagelamp.db'), { readOnly: true }); const row = db.prepare("SELECT value FROM settings WHERE key = 'app.reminders_unseen'").get(); db.close(); return row?.value; } catch (e) { return String(e); } };
const deadlines = [];
/** The stand-in calendar with these deadlines too: [title, hours from now]. */
const calendar = (more) => {
  const stamp = (h) => new Date(Date.now() + h * 36e5).toISOString().slice(0, 16).replace(/[-:]/g, '') + '00Z'; deadlines.push(...more.map(([t, h]) => [t, stamp(h)]));
  fs.writeFileSync(path.join(work, 'cal.ics'), ['BEGIN:VCALENDAR', 'VERSION:2.0', 'PRODID:-//Demo//EN', ...deadlines.flatMap(([t, at], i) => ['BEGIN:VEVENT', `UID:event-assignment-${i + 1}`, 'DTSTAMP:20261201T000000Z', `DTSTART:${at}`, `DTEND:${at}`, `SUMMARY:${t}`, 'END:VEVENT']), 'END:VCALENDAR', ''].join('\r\n'));
};
const seed = async () => {
  // The key for programs that start at login isn't there on a fresh Windows Server account (found on 2026-12-24).
  if (WIN) log('     the Run key:', pwsh("Test-Path 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Run'"), '· do not disturb:', pwsh("(Get-ItemProperty 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Notifications\\Settings' -ErrorAction SilentlyContinue) | Out-String").replace(/\s+/g, ' ').slice(0, 300));
  const courses = path.join(work, 'courses'); fs.mkdirSync(path.join(courses, 'DEMO101 Pottery', 'Week 1'), { recursive: true }); fs.writeFileSync(path.join(courses, 'DEMO101 Pottery', 'Week 1', 'kilns.md'), '# Kilns\n\nClay is fired twice.\n');
  // Due in 23 and 47 hours: the reminders of 24 and 48 hours before came due an hour ago.
  calendar([['Problem set 1 [DEMO101]', 23], ['Essay outline [DEMO101]', 47]]);
  fs.writeFileSync(path.join(work, 'feed.mjs'), `import http from 'node:http'; import fs from 'node:fs'; http.createServer((q, r) => { r.setHeader('content-type', 'text/calendar'); r.end(fs.readFileSync(${JSON.stringify(path.join(work, 'cal.ics'))})); }).listen(18765, '127.0.0.1');`);
  spawn(process.execPath, [path.join(work, 'feed.mjs')], { detached: true, stdio: 'ignore' }).unref(); await until('the feed', async () => (await fetch('http://127.0.0.1:18765/')).ok);
  if (WIN) for (const root of ['HKCU', 'HKLM']) run('reg', 'add', `${root}\\Software\\Policies\\Microsoft\\Edge\\WebView2\\AdditionalBrowserArguments`, '/v', 'pagelamp-desktop.exe', '/t', 'REG_SZ', '/d', `--remote-debugging-port=${PORT} --remote-allow-origins=*`, '/f');
  { const is = ANSWER === 'back' ? OLD : BUILD; check(`${is} is installed`, cli('--version') === `pagelamp ${is}`, cli('--version')); } log(cli('folder', 'add', courses).split('\n')[0]);
  // ANSWER=quiet: the address is stored by a command on its own, another program to macOS.
  if (MAC && ANSWER === 'quiet') run('/usr/bin/ditto', PROGRAM, path.join(work, 'alone', 'pagelamp'));
  const r = spawnSync(MAC && ANSWER === 'quiet' ? path.join(work, 'alone', 'pagelamp') : PROGRAM, ['ical', 'add'], { encoding: 'utf8', input: 'http://127.0.0.1:18765/cal.ics\n', timeout: 60000 }); log(`${r.stdout}${r.stderr}`.trim().split('\n')[0]); if (MAC && ANSWER === 'quiet') log(run(path.join(work, 'alone', 'pagelamp'), 'sync').all.split('\n').at(-1)); else log(cli('sync').split('\n').at(-1));
};
const consent = async () => {
  await start(); check('no notification before the student said yes', !(await look('before', /PageLamp|Reminders/, 4000))); check('no login item yet', !loginItem(), loginItem());
  await (p.link ? p.link('Settings') : p.press('Settings')); await until('the switch', async () => (await p.text()).includes(SWITCH)); check('it is off', (await p.on(SWITCH)) === false); await p.press(SWITCH); await until('it to be on', () => p.on(SWITCH));
  // macOS: this is where it may ask. Elsewhere the notice comes at once.
  const came = await look('turned-on', MAC ? /PageLamp/ : /Reminders are on/); check(MAC ? 'macOS asks, or shows the notice' : 'the notice "Reminders are on" arrives', came);
  if (MAC && ANSWER !== 'none') {
    const words = ANSWER !== 'refuse' ? ['Allow'] : ["Don’t Allow", "Don't Allow"]; let r; for (const w of words) { r = ax('do', center(), 'PageLamp', w); if (r.code === 0) break; }
    log(`     answered ${ANSWER}: ${r.out}`); await sleep(1500); await look(`answered-${ANSWER}`, /Reminders are on/, 8000);
  }
  await sleep(1500); check('the login item is there', loginItem().includes('--hidden'), loginItem()); log('     login item:', loginItem().slice(0, 700));
  if (CARD && WIN) check('its path stands in quotes', /^"[^"]+pagelamp-desktop[.]exe" --hidden$/.test(loginItem()), loginItem());
  if (CARD && MAC) { let said = ''; for (let i = 0; i < 20 && !/background[^\n]*PageLamp|PageLamp[^\n]*background|Software from/i.test(said); i++) { await sleep(2000); said = ax('tree', center()).out; } check("macOS's own notice names PageLamp, nobody else", /“PageLamp” (can run|added items)/.test(said) && !/Software from/.test(said), said.split('\n').filter((l) => /background/i.test(l)).join(' | ')); picture('login-item-notice'); }
  const text = await p.text(); log('     Settings says:', text.split('\n').filter((l) => /tray|login|Not seeing|reminds/i.test(l)).join(' | ')); picture('settings');
};
const due = async () => {
  await quit(); await start(); const arrives = await look('due', /Problem set 1/, 20000); const both = /Essay outline/.test(system());
  if (MAC && ANSWER !== 'allow') log(`note  without permission: ${arrives ? 'it is shown all the same' : 'nothing is seen'}`); else check(MAC ? 'what is due shows a banner with PageLamp in front' : 'what is due arrives at the start, both of them', arrives && both, system());
  if (WIN) { run('cmd', '/c', 'start', 'ms-actioncenter:'); await sleep(3000); picture('center'); run('cmd', '/c', 'start', 'ms-actioncenter:'); await sleep(1500); }
  // Whatever became of them, PageLamp counts them as shown.
  log('     pagelamp remind says now:', JSON.stringify(cli('remind')));
  if (CARD) { const here = await p.text(); check('the card lists what came due before the start', /Since you last opened PageLamp[\s\S]*Problem set 1[\s\S]*Essay outline/.test(here), here.slice(0, 600)); check('and the way to the settings', here.includes('Not seeing these as notifications?')); picture('due-card'); await p.press('Got it'); await sleep(1500); check('"Got it" takes it away', !(await p.text()).includes('Since you last opened')); }
  await p.press('Courses'); await sleep(800); log('     Courses says:', (await p.text()).includes('Since you last opened') ? 'the card "Since you last opened PageLamp"' : 'nothing of them');
};
// Linux: the tray's item and its menu, over the bus, as a desktop with a tray reads them.
const bus = (...a) => run('busctl', '--user', '--json=short', '--', ...a).out, WATCHER = ['org.kde.StatusNotifierWatcher', '/StatusNotifierWatcher', 'org.kde.StatusNotifierWatcher'];
const trayItem = () => { try { const [item] = JSON.parse(bus('get-property', ...WATCHER, 'RegisteredStatusNotifierItems')).data; if (!item) return null; const at = item.indexOf('/'), [name, object] = at > 0 ? [item.slice(0, at).replace(/@$/, ''), item.slice(at)] : [item, '/StatusNotifierItem'];
  const get = (what) => { try { return JSON.parse(bus('get-property', name, object, 'org.kde.StatusNotifierItem', what)).data; } catch { return null; } }; return { name, object, id: get('Id'), title: get('Title'), icon: get('IconName'), status: get('Status'), menu: get('Menu') }; } catch { return undefined; } };
const trayMenu = (item) => { const said = bus('call', item.name, item.menu, 'com.canonical.dbusmenu', 'GetLayout', 'iias', '0', '-1', '0'); try { return JSON.parse(said).data[1][2].map((x) => ({ id: x.data[0], label: x.data[1].label?.data ?? '(line)' })); } catch { return said.slice(0, 600); } };
const trayPress = (item, id) => run('busctl', '--user', '--', 'call', item.name, item.menu, 'com.canonical.dbusmenu', 'Event', 'isvu', String(id), 'clicked', 's', '', '0').all;
const tray = async () => {
  const [pid] = pids(); check('one PageLamp, with its window', pids().length === 1 && windows().length === 1, JSON.stringify([pids(), windows()]));
  if (MAC) log(`     menu bar:\n${ax('tree', pid, 'menu').out.split('\n').map((l) => `       ${l}`).join('\n')}`);
  close(); await sleep(2500); picture('closed'); check('closing hides the window, and PageLamp goes on', pids()[0] === pid && windows().length === 0, JSON.stringify([pids(), windows()]));
  // A click on a notification of ours, while no window is there.
  if (MAC && ANSWER === 'allow') { const r = ax('do', center(), 'Problem set 1', 'AXPress'); await sleep(2500); log(`note  a click on the notification (${r.out}): ${windows().length ? 'the window comes' : 'no window'}`); picture('clicked'); if (windows().length) { close(); await sleep(1500); } }
  if (MAC) {
    const click = ax('menubar', pid, 'AXPress'); await sleep(2000); log(`note  a click on the item in the menu bar (${click.out}): ${windows().length ? 'the window comes' : 'no window'}`); picture('menubar-click'); if (windows().length) { close(); await sleep(1500); }
    // The menu is shown while this waits for it: another process looks meanwhile.
    spawn(path.join(work, 'ax'), ['menubar', pid, 'AXShowMenu'], { stdio: 'ignore' }); await sleep(1500); picture('menu'); log(`     menu opened:\n${ax('tree', pid, 'menu').out.split('\n').map((l) => `       ${l}`).join('\n')}`);
    const o = ax('do', pid, 'Open PageLamp', 'AXPress', 'menu'); await sleep(2000); check('"Open PageLamp" in the menu bar shows the window', windows().length === 1, `${o.out} ${JSON.stringify(windows())}`); close(); await sleep(1500); }
  if (LINUX) { const item = trayItem(); log('     tray:', item === undefined ? 'this desktop has none' : JSON.stringify(item)); picture('tray');
    if (item) { const menu = trayMenu(item); log('     its menu:', JSON.stringify(menu)); check('the tray has its icon, with a menu to open and to quit', Array.isArray(menu) && ['Open PageLamp', 'Quit PageLamp'].every((l) => menu.some((m) => m.label.replaceAll('_', '') === l)), JSON.stringify(menu));
      if (Array.isArray(menu)) { log('     pressed:', trayPress(item, menu.find((m) => /Open/.test(m.label))?.id)); await sleep(2500); check('"Open PageLamp" in the tray shows the window', windows().length === 1, JSON.stringify(windows())); picture('tray-opened'); close(); await sleep(2000); } }
    else if (GNOME) check('GNOME with its extension shows the icon', false, String(item)); }
  // Opened again, as from the Dock or the start menu.
  if (MAC) run('/usr/bin/open', APP); else spawn(APP, [], { detached: true, stdio: 'ignore' }).unref();
  await sleep(4000); check('opening PageLamp again shows the one that runs', pids().length === 1 && pids()[0] === pid && windows().length === 1, JSON.stringify([pids(), windows()]));
};
const login = async () => {
  if (MAC) { ax('quit', pids()[0]); await until('it to end', () => !pids().length, 20000); } else { for (const x of pids()) WIN ? run('taskkill', '/f', '/pid', x) : run('kill', x); await until('it to end', () => !pids().length, 20000); }
  // As a login does it: launchd loads the agent; elsewhere the entry's own command is run.
  if (MAC) log('     launchd:', run('/bin/launchctl', 'bootstrap', `gui/${process.getuid()}`, LOGIN).all || 'loaded');
  // The value's own words, as a command line: that is what Windows runs at a login.
  if (WIN) log('     started:', pwsh("(Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{ CommandLine = (Get-ItemProperty 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Run').PageLamp }).ReturnValue"));
  if (LINUX) spawn('sh', ['-c', loginItem().match(/Exec=(.*? --hidden)/)[1]], { detached: true, stdio: 'ignore' }).unref();
  await until('PageLamp to start', () => pids().length, 30000).catch(() => {}); await sleep(8000); picture('hidden-start');
  check('the login item starts PageLamp without a window', pids().length === 1 && windows().length === 0, JSON.stringify([pids(), windows()]));
  if (MAC) { const [pid] = pids(); log(`     menu bar: ${ax('tree', pid, 'menu').out.replaceAll('\n', ' ')}`); run('/usr/bin/open', APP); } else spawn(APP, [], { detached: true, stdio: 'ignore' }).unref();
  await sleep(4000); check('opened by the student, its window comes', pids().length === 1 && windows().length === 1, JSON.stringify([pids(), windows()])); picture('opened-after-login');
};
// The usual case: PageLamp waits in the tray without a window, and something comes due.
const hidden = async () => {
  if (MAC) { ax('quit', pids()[0]); await until('it to end', () => !pids().length, 20000); } else { for (const x of pids()) WIN ? run('taskkill', '/f', '/pid', x) : run('kill', x); await until('it to end', () => !pids().length, 20000); }
  calendar([['Reading quiz [DEMO101]', 21]]); log(cli('sync').split('\n').at(-1));
  if (MAC) log('     launchd:', run('/bin/launchctl', 'kickstart', `gui/${process.getuid()}/dev.pagelamp.desktop`).all || 'started'); else spawn(APP, ['--hidden'], { detached: true, stdio: 'ignore' }).unref();
  const came = await look('hidden-due', /Reading quiz/, 30000); if (MAC && ANSWER !== 'allow') log(`note  refused, and hidden: ${came ? 'it is shown all the same' : 'nothing is seen'}`); else check('what comes due while PageLamp waits in the tray arrives', came, system()); check('no window came with it', !windows().length, JSON.stringify(windows()));
  if (MAC && came && !CARD) { const r = ax('do', center(), 'Reading quiz', 'AXPress'); await sleep(3000); log(`note  a click on it (${r.out}): ${windows().length ? 'the window comes' : 'no window'}`); picture('hidden-clicked'); }
  if (MAC) run('/usr/bin/open', APP); else spawn(APP, [], { detached: true, stdio: 'ignore' }).unref(); await sleep(4000);
  if (CARD && !LINUX) { await attach(); await until('the page', async () => /Courses/.test(await p.text()), 20000); await sleep(1500); const here = await p.text(); check('opened, the card lists what was sent meanwhile, and only that', /Since you last opened PageLamp[\s\S]*Reading quiz/.test(here) && !/Since you last opened PageLamp[\s\S]*Essay outline[\s\S]*Got it/.test(here), here.slice(0, 600)); picture('hidden-card'); }
  if (CARD) log('     stored:', JSON.stringify(stored()));
};
// A click on a notification while PageLamp has no window; on macOS also while it isn't running any more.
const press = async (words) => {
  if (MAC) { let r = { code: 1, out: 'not there' }; for (const t0 = Date.now(); Date.now() - t0 < 30000 && r.code !== 0;) { await sleep(150); r = ax('do', center(), words, 'AXPress'); } return r.out; }
  if (GNOME) { await until('the notice', () => system().includes(words), 30000); await sleep(900); picture('click-banner'); run('xdotool', 'mousemove', '640', '90', 'click', '1'); return 'a click where GNOME shows its banner'; }
  await until('the toast', () => system().includes(words), 30000); run('cmd', '/c', 'start', 'ms-actioncenter:'); await sleep(3000); picture('click-list');
  // The newest one stands open at the top of the list (seen in the picture); its words are no elements that automation finds.
  return pwsh(`Add-Type -Namespace Mouse -Name M -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y); [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint x, uint y, uint d, System.IntPtr e);'; [Mouse.M]::SetCursorPos(800, 270); Start-Sleep -Milliseconds 400; [Mouse.M]::mouse_event(2, 0, 0, 0, 0); [Mouse.M]::mouse_event(4, 0, 0, 0, 0); 'a click on it in the list'`);
};
const click = async () => {
  // (Windows 11 on arm: the runner's setup page lies over everything.)
  if ((MAC && ANSWER !== 'allow') || (LINUX && !GNOME) || (WIN && process.arch === 'arm64')) return;
  const end = async () => { if (MAC) ax('quit', pids()[0]); else { if (LINUX) await Promise.resolve(p.close()).catch(() => {}); for (const x of pids()) WIN ? run('taskkill', '/f', '/pid', x) : run('kill', x); } await until('it to end', () => !pids().length, 20000); };
  const hiddenWith = (title, hours) => { calendar([[`${title} [DEMO101]`, hours]]); log(cli('sync').split('\n').at(-1)); if (MAC) run('/bin/launchctl', 'kickstart', `gui/${process.getuid()}/dev.pagelamp.desktop`); else spawn(APP, ['--hidden'], { detached: true, stdio: 'ignore' }).unref(); };
  await end(); hiddenWith('Field notes', 20); const how = await press('Field notes'); await sleep(4000); picture('clicked-hidden');
  const came = windows().length === 1; if (CLICKS) check('a click on a notification shows the window', came, how); else log(`note  a click on a notification while no window is there (${how}): ${came ? 'the window comes' : 'NO window'}`);
  if (MAC) { await end(); hiddenWith('Term paper', 19); await until('its banner', () => system().includes('Term paper'), 30000); await end(); const late = await press('Term paper'); await sleep(8000); picture('clicked-ended'); log('     its arguments:', pids()[0] ? run('ps', '-o', 'args=', '-p', pids()[0]).out : 'not running'); const opened = pids().length === 1 && windows().length === 1; if (CLICKS) check('a click after PageLamp has ended starts it with its window', opened, `${late} ${JSON.stringify([pids(), windows()])}`); else log(`note  a click after PageLamp has ended (${late}): ${opened ? 'it starts with its window' : JSON.stringify([pids(), windows()])}`); }
  if (MAC) run('/usr/bin/open', APP); else spawn(APP, [], { detached: true, stdio: 'ignore' }).unref(); await sleep(4000);
};
// An update of a PageLamp that a login started, without a window, and that waited in the tray (NEXT: the version on
// the test channel; not for the .deb, which doesn't update itself). Right after `hidden`: the student opened the window.
const update = async () => {
  if (!NEXT || LINUX) return;
  const item = loginItem(), [old] = pids(), version = () => cli('--version').replace('pagelamp ', ''); check('it was started for the tray', /--hidden/.test(WIN ? pwsh(`(Get-CimInstance Win32_Process -Filter "ProcessId=${old}").CommandLine`) : run('ps', '-o', 'args=', '-p', old).out), old);
  await attach(); await (p.link ? p.link('Settings') : p.press('Settings')); await p.press('Check now'); await until('the new version', async () => (await p.text()).includes(`PageLamp ${NEXT} is available`), 90000);
  await p.press('Install and restart…'); await until('its question', async () => (await p.text()).includes(`Install PageLamp ${NEXT}?`)); picture('update-asks'); await p.press('Install and restart'); const t0 = Date.now();
  await until('the new version on the disk', () => version() === NEXT, 180000); const back = await until('it to come back by itself', () => { const now = pids(); return now.length === 1 && now[0] !== old && windows().length === 1; }, 60000).then(() => true, () => false);
  log(`     back after ${Date.now() - t0} ms`); await sleep(8000); picture('updated'); check('after the update one PageLamp runs, WITH its window', back && pids().length === 1 && windows().length === 1, JSON.stringify([old, pids(), windows()]));
  // (An item of beta.1.1 gets quotes on Windows and the app's name on macOS; where there was none, none is made.)
  check(item ? 'the login item starts the same program, hidden' : 'there was no login item, and none was made', item ? loginItem().includes(MAC ? `<string>${MAIN}</string><string>--hidden</string>` : APP) && loginItem().includes('--hidden') : !loginItem(), `${item} -> ${loginItem()}`); log('     login item before:', item, '\n     login item now:   ', loginItem());
  await attach(); await until('the page', async () => /Settings/.test(await p.text()), 30000); if (/What's new in/.test(await p.text())) await p.press('Got it'); await p.press('Settings'); await until('the switch', async () => (await p.text()).includes(SWITCH)); check('reminders are on, as before', await p.on(SWITCH)); log('     Settings says:', (await p.text()).split('\n').filter((l) => /log in|login|updated to/i.test(l)).join(' | ')); if (MAC) check('the menu bar has its item', /AXMenuBarItem/.test(ax('tree', pids()[0], 'menu').out));
  const [now] = pids(); close(); await sleep(2500); check('closing hides it, as before the update', pids()[0] === now && !windows().length, JSON.stringify([pids(), windows()]));
  if (MAC) run('/usr/bin/open', APP); else spawn(APP, [], { detached: true, stdio: 'ignore' }).unref(); await sleep(4000); await attach();
};
// Linux: the keyring is locked (as after a login without a password), an automatic sync is due, and PageLamp starts
// hidden: does something come up that asks for the keyring's password?
const everything = () => run('sh', '-c', 'for w in $(xdotool search --onlyvisible --name "." 2>/dev/null); do echo "$(xdotool getwindowname $w) [$(xdotool getwindowclassname $w 2>/dev/null)]"; done | sort -u').out;
const locked = async () => {
  if (!LINUX || ANSWER === 'gnome') return;
  for (const x of pids()) run('kill', x); await until('it to end', () => !pids().length, 20000);
  const ask = (...a) => run('gdbus', 'call', '--session', '--dest', 'org.freedesktop.secrets', ...a), state = () => ask('--object-path', '/org/freedesktop/secrets/collection/login', '--method', 'org.freedesktop.DBus.Properties.Get', 'org.freedesktop.Secret.Collection', 'Locked').all;
  log('     keyring before:', state()); log('     locked:', ask('--object-path', '/org/freedesktop/secrets', '--method', 'org.freedesktop.Secret.Service.Lock', "[objectpath '/org/freedesktop/secrets/collection/login']").all, '· now:', state());
  run('sudo', 'timedatectl', 'set-ntp', 'false'); log('     clock 13 hours on:', run('sudo', 'date', '-s', '+13 hours').all); log('     windows before:', everything().replaceAll('\n', ' | '));
  spawn('sh', ['-c', loginItem().match(/Exec=(.*? --hidden)/)[1]], { detached: true, stdio: 'ignore' }).unref();
  let came = ''; const t0 = performance.now(); while (performance.now() - t0 < 90000) { const now = everything(); if (/keyring|unlock|password|prompt|gcr/i.test(now)) { came = `${((performance.now() - t0) / 1000).toFixed(0)} s: ${now.replaceAll('\n', ' | ')}`; break; } await sleep(1500); }
  picture('locked-keyring'); if (QUIET) check('a locked keyring and a hidden start: nobody is asked', !came, came); log(`note  a locked keyring and a hidden start: ${came ? `a question comes up after ${came}` : 'nothing comes up in 90 s'}`); log('     windows now:', everything().replaceAll('\n', ' | ')); log('     prompter:', run('pgrep', '-af', 'gcr|prompter').out || 'none', '· keyring:', state());
  log('     pagelamp status:', JSON.parse(run(PROGRAM, '--json', 'status').out || '{"sources":[]}').sources.map((s) => `${s.label}: ${s.last_synced_at} ${s.last_error_kind ?? ''} ${s.last_error ?? ''}`).join(' | '));
  for (const x of pids()) run('kill', x);
  if (QUIET) { await Promise.resolve(p.close()).catch(() => {}); await until('it to end', () => !pids().length, 20000); log('     pagelamp status:', cli('status').replaceAll('\n', ' | ')); await start(); const here = await p.text(); check('Courses says that the keyring is locked', /keyring is locked/i.test(here), here.slice(0, 700)); picture('locked-courses');
    await (p.link ? p.link('Sources & sync') : p.press('Sources & sync')); await sleep(2500); const there = await p.text(); check('Sources says so of the source', /keyring is locked/i.test(there), there.slice(0, 900)); log('     Sources says:', there.match(/[^\n]*keyring is locked[^\n]*/i)?.[0]); picture('locked-sources');
    await p.press('Sync Calendar feed now'); await sleep(6000); picture('locked-asked'); log('     after "Sync now":', everything().replaceAll('\n', ' | ')); if (!GNOME) check('"Sync now" lets the keyring ask', /unlock|keyring|password/i.test(everything()), everything()); await Promise.resolve(p.close()).catch(() => {}); for (const x of pids()) run('kill', x); }
  run('sh', '-c', 'pkill -f gcr-prompter; sleep 1; printf throwaway | gnome-keyring-daemon --unlock > /dev/null'); await sleep(1500); log('     keyring for what follows:', state());
};
const off = async () => {
  // (Linux: only a window that the driver has started can be pressed. Not after the locked keyring, which stays locked.)
  if (LINUX && !GNOME) return;
  if (LINUX) { await Promise.resolve(p.close()).catch(() => {}); for (const x of pids()) run('kill', x); await until('it to end', () => !pids().length, 20000); await start(); } else await attach();
  await (p.link ? p.link('Settings') : p.press('Settings')); await until('the switch', async () => (await p.text()).includes(SWITCH)); await p.press(SWITCH); await sleep(2500);
  check('turned off, the login item is gone', !loginItem(), loginItem()); if (MAC) check('and so is the item in the menu bar', !/AXMenuBarItem/.test(ax('tree', pids()[0], 'menu').out), ax('tree', pids()[0], 'menu').out);
  if (LINUX) { await sleep(3000); const item = trayItem(); check('and so is the icon in the tray', !item || item.status === 'Passive', JSON.stringify(item)); picture('tray-off'); }
  close(); await until('it to end', () => !pids().length, 15000).catch(() => {}); check('closing the window ends PageLamp again', !pids().length, JSON.stringify(pids()));
  log('     what is left:', WIN ? pwsh("(Get-ItemProperty 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run' -ErrorAction SilentlyContinue) | Select-Object PageLamp | ConvertTo-Json -Compress") : fs.existsSync(path.dirname(LOGIN)) ? fs.readdirSync(path.dirname(LOGIN)).join(' ') : 'no folder', '· stored:', CARD ? JSON.stringify(stored()) : '');
  const items = () => run('sudo', 'sfltool', 'dumpbtm').out.split(/\n(?= #\d+:)/).filter((x) => /pagelamp/i.test(x)).map((x) => ['Name', 'Type', 'Disposition', 'Identifier', 'URL'].map((k) => x.match(new RegExp(`^\\s*${k}: (.*)$`, 'm'))?.[1]).filter(Boolean).join(' · ')); if (MAC) log("     macOS's list of background items:", items().join(' || ') || 'nothing of PageLamp');
  // A new deadline whose reminder is due: no notification any more, a card in the app instead.
  if (LINUX) await Promise.resolve(p.close()).catch(() => {}); calendar([['Lab report [DEMO101]', 22]]); log(cli('sync').split('\n').at(-1)); const had = system(); await start();
  const came = await look('after-off', /Lab report/, 10000); check('turned off, no reminder comes as a notification', !came || had.includes('Lab report')); const text = await p.text(); check('the app shows it instead, "Since you last opened PageLamp"', /Since you last opened PageLamp[\s\S]*Lab report/.test(text), text.slice(0, 700)); picture('card');
  if (MAC) { ax('quit', pids()[0]); await until('it to end', () => !pids().length, 20000); fs.rmSync(APP, { recursive: true }); await sleep(20000); log("     macOS's list after PageLamp was deleted:", items().join(' || ') || 'nothing of PageLamp'); }
};
// macOS (#213): opened from the disk image, no login item is made; moved and opened again, it is.
const image = async () => {
  const MOVE = "hasn't been moved to your Applications folder yet"; await start(); await p.press('Settings'); await until('the switch', async () => (await p.text()).includes(SWITCH)); await p.press(SWITCH); await until('it to be on', () => p.on(SWITCH)); await sleep(2500);
  check('no login item from the disk image', !loginItem(), loginItem()); check('Settings asks to move PageLamp', (await p.text()).includes(MOVE), await p.text()); picture('image-must-move');
  ax('quit', pids()[0]); await until('it to end', () => !pids().length, 20000); run('/usr/bin/ditto', APP, '/Applications/PageLamp.app'); APP = '/Applications/PageLamp.app'; PROGRAM = `${APP}/Contents/MacOS/pagelamp`;
  await start(); await sleep(3000); check('opened from Applications, it makes the login item, for that place', loginItem().includes('<string>/Applications/PageLamp.app/Contents/MacOS/pagelamp-desktop</string><string>--hidden</string>'), loginItem());
  await p.press('Settings'); await sleep(1500); const text = await p.text(); check('Settings says nothing of it any more', !text.includes(MOVE) && !/turned off in your system|isn't among the programs/.test(text), text); picture('image-moved');
  // Moved later, by hand, and opened there: the item names the new place; what is in it stays.
  const before = loginItem(), to = path.join(HOME, 'Applications', 'PageLamp.app'); ax('quit', pids()[0]); await until('it to end', () => !pids().length, 20000); fs.mkdirSync(path.dirname(to), { recursive: true }); fs.renameSync(APP, to); APP = to; PROGRAM = `${APP}/Contents/MacOS/pagelamp`;
  await start(); await sleep(3000); check('moved again and opened there, the login item follows', loginItem() === before.replace('/Applications/PageLamp.app/', `${to}/`) && loginItem() !== before, loginItem()); check('it belongs to PageLamp', loginItem().includes('<key>AssociatedBundleIdentifiers</key> <string>dev.pagelamp.desktop</string>'), loginItem());
};
// macOS (#214): an automatic sync is due, and the address belongs to another program's entry: macOS isn't made to ask.
const quiet = async () => {
  const asks = () => JSON.parse(ax('windows').out).filter((w) => /SecurityAgent|CoreServicesUIAgent|coreautha/i.test(w.owner)).map((w) => w.owner); const feed = () => JSON.parse(cli('--json', 'status')).sources.find((s) => /ical/.test(s.kind ?? s.id));
  // Reminders on, so that a login starts it without a window.
  await start(); await p.press('Settings'); await until('the switch', async () => (await p.text()).includes(SWITCH)); await p.press(SWITCH); await until('the login item', () => loginItem()); await sleep(2000); ax('quit', pids()[0]); await until('it to end', () => !pids().length, 20000);
  run('sudo', 'systemsetup', '-setusingnetworktime', 'off'); log('     clock 13 hours on:', run('sh', '-c', 'sudo date "$(date -v+13H +%m%d%H%M%Y)"').all); const before = feed()?.last_synced_at;
  run('/bin/launchctl', 'bootstrap', `gui/${process.getuid()}`, LOGIN); let came = []; for (let i = 0; i < 60 && !came.length; i++) { await sleep(1000); came = asks(); } picture('quiet-hidden'); check('started hidden with an automatic sync due, macOS asks nothing in a minute', pids().length === 1 && !windows().length && !came.length, JSON.stringify([pids(), windows(), came])); if (came.length) return;
  log('     synced meanwhile:', JSON.parse(cli('--json', 'status')).sources.map((x) => `${x.label} ${x.last_synced_at}`).join(' | '));
  await start(); for (let i = 0; i < 30 && !came.length; i++) { await sleep(1000); came = asks(); } picture('quiet-start'); check('opened by the student, macOS still asks nothing', !came.length, came.join(' ')); if (came.length) return;
  const here = await p.text(); check('Courses says that the feed waits', /Calendar feed is waiting for you/.test(here) && /Your Mac asks for your password/.test(here), here.slice(0, 700)); check('it was not read', feed()?.last_synced_at === before, `${before} ${feed()?.last_synced_at}`);
  await p.press('Sources & sync'); await sleep(2000); const there = await p.text(); check('Sources says so of the source', /Waiting for you/.test(there), there.slice(0, 900)); picture('quiet-sources'); log('     pagelamp status:', cli('status').split('\n').filter((l) => /wait|keychain/i.test(l)).join(' | '));
  await p.press('Sync Calendar feed now'); for (let i = 0; i < 20 && !came.length; i++) { await sleep(1000); came = asks(); } picture('quiet-asked'); check('"Sync now" lets macOS ask (nobody answers it here)', came.length > 0, JSON.stringify(came));
};
// "In the background": PageLamp starts at a login on some day, without a window, and runs on. On the next Monday nobody
// opens it: the automatic sync, the week's reminder and Monday's note (a stand-in model on this computer) come by themselves?
const clockTo = (date) => {
  const z = (n) => String(n).padStart(2, '0'), at = `${date.getFullYear()}-${z(date.getMonth() + 1)}-${z(date.getDate())} ${z(date.getHours())}:${z(date.getMinutes())}:00`;
  if (WIN) return pwsh(`Stop-Service w32time -ErrorAction SilentlyContinue; Set-Date '${at}'`);
  if (LINUX) { run('sudo', 'timedatectl', 'set-ntp', 'false'); return run('sudo', 'date', '-s', at).all; }
  run('sudo', 'systemsetup', '-setusingnetworktime', 'off'); return run('sudo', 'date', `${z(date.getMonth() + 1)}${z(date.getDate())}${z(date.getHours())}${z(date.getMinutes())}${date.getFullYear()}`).all;
};
const monday = async () => {
  const NOTE = TRY === 99 ? 'Prepare my weekly note on Mondays' : 'Prepare my weekly note when I open PageLamp on Monday', file = path.join(work, 'models.jsonl'), notes = () => (fs.existsSync(file) ? fs.readFileSync(file, 'utf8') : '').split('\n').filter((l) => l.includes('"kind":"note"')).length;
  spawn(process.execPath, [path.join('.github', 'trial', 'model.mjs'), '11434', file], { detached: true, stdio: 'ignore' }).unref(); await sleep(1500);
  log(cli('ai', 'add', 'ollama').split('\n').at(-1)); log(cli('ai', 'use', 'weekly-note', 'ollama', 'stand-in', '--yes').split('\n').at(-1));
  if (LINUX) await Promise.resolve(p.close()).catch(() => {}); else if (MAC) ax('quit', pids()[0]); for (const x of LINUX ? pids() : []) run('kill', x); if (WIN) await quit(); await until('it to end', () => !pids().length, 20000);
  await start(); await (p.link ? p.link('Settings') : p.press('Settings')); await until('the switch for Mondays', async () => (await p.text()).includes(NOTE)); await p.press(NOTE); await until('it to be on', () => p.on(NOTE)); await sleep(1500); picture('monday-setting');
  if (LINUX) await Promise.resolve(p.close()).catch(() => {}); else if (MAC) ax('quit', pids()[0]); else await quit(); for (const x of LINUX ? pids() : []) run('kill', x); await until('it to end', () => !pids().length, 20000);
  if (MAC) log('     launchd:', run('/bin/launchctl', 'bootstrap', `gui/${process.getuid()}`, LOGIN).all || 'loaded'); else spawn(APP, ['--hidden'], { detached: true, stdio: 'ignore' }).unref();
  await until('PageLamp', () => pids().length, 30000); await sleep(7 * 60000); const [pid] = pids(), n = notes(); check('seven minutes later it still runs, without a window', pids().length === 1 && !windows().length, JSON.stringify([pids(), windows()]));
  const synced = () => JSON.parse(cli('--json', 'status')).sources.map((x) => `${x.label} ${x.last_synced_at}`), before = synced(); calendar([['Monday quiz [DEMO101]', 24 * 7]]);
  const to = new Date(); to.setDate(to.getDate() + ((8 - to.getDay()) % 7 || 7)); to.setHours(10, 0, 0, 0); log('     the clock:', clockTo(to), '· synced before:', before.join(' | ')); const day = to.toISOString().slice(0, 10);
  const t0 = performance.now(), took = {}, since = () => `${Math.round((performance.now() - t0) / 1000)} s`;
  while (performance.now() - t0 < 12 * 60000 && !(took.sync && took.note && took.week)) { await sleep(5000);
    if (!took.week && /Your week in PageLamp/.test(system())) { took.week = since(); picture('monday-week'); }
    if (!took.sync && synced().every((x) => x.includes(day))) took.sync = since();
    if (!took.note && notes() > n) { took.note = since(); picture('monday-note'); } }
  log('     after the clock was set:', JSON.stringify(took), '· synced:', synced().join(' | ')); await sleep(3000);
  check('it is the same PageLamp, and no window came', pids().length === 1 && pids()[0] === pid && !windows().length, JSON.stringify([pid, pids(), windows()]));
  check('the automatic sync ran', !!took.sync); check("the week's reminder came", !!took.week, system()); check("Monday's note was written, once", !!took.note && notes() === n + 1, `${notes()} ${n}`); log('     saved notes:', cli('note', '--saved').split('\n').slice(0, 4).join(' | '));
  if (MAC) run('/usr/bin/open', APP); else if (!LINUX) spawn(APP, [], { detached: true, stdio: 'ignore' }).unref(); else return;
  await sleep(5000); await attach(); await until('the page', async () => /Courses/.test(await p.text()), 20000); const here = await p.text(); check('opened on that Monday, the note stands there', /Prepared on Monday|noteword/.test(here), here.slice(0, 900)); picture('monday-opened');
};
// ----- there and back: the published beta.1, this build over it (What's new), reminders on, beta.1 over it again, a
// login, and this build once more to turn them off. Installed as a student does it: on Windows page by page.
const install = async (which) => {
  if (MAC) { const at = path.join(work, 'image2'); fs.mkdirSync(at, { recursive: true }); run('/usr/bin/hdiutil', 'attach', '-nobrowse', '-readonly', '-mountpoint', at, path.join(work, which === 'old' ? 'old.dmg' : 'test.dmg')); fs.rmSync(APP, { recursive: true }); run('/usr/bin/ditto', path.join(at, 'PageLamp.app'), APP); run('/usr/bin/hdiutil', 'detach', at); }
  if (WIN) {
    const file = which === 'old' ? 'old-setup' : 'setup', script = path.join(work, 'installer.ps1');
    fs.writeFileSync(script, `param([string]$Name)
Add-Type @'
using System; using System.Collections.Generic; using System.Runtime.InteropServices; using System.Text;
public static class I { delegate bool Each(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(Each e, IntPtr l); [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr p, Each e, IntPtr l); [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h, StringBuilder s, int n); [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h); [DllImport("user32.dll")] static extern bool IsWindowEnabled(IntPtr h);
  [DllImport("user32.dll")] static extern IntPtr GetDlgItem(IntPtr h, int id); [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l); [DllImport("user32.dll")] static extern IntPtr SendMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
  public static string Next(uint of) { string said = ""; EnumWindows((h, l) => { uint q; GetWindowThreadProcessId(h, out q); if (q != of || !IsWindowVisible(h)) return true; var b = GetDlgItem(h, 1); if (b == IntPtr.Zero) return true;
    EnumChildWindows(h, (c, m) => { if (IsWindowVisible(c)) { var s = new StringBuilder(400); GetWindowTextW(c, s, 400); if (s.Length > 0) said += s + (SendMessageW(c, 0xF0, IntPtr.Zero, IntPtr.Zero) == (IntPtr)1 ? " (x)" : "") + " | "; } return true; }, IntPtr.Zero);
    if (IsWindowEnabled(b)) { if (said.Contains("&Finish")) { // The last page takes no such message: the mouse.
        SetForegroundWindow(h); System.Threading.Thread.Sleep(400); R r; GetWindowRect(b, out r); SetCursorPos((r.L + r.Ri) / 2, (r.T + r.B) / 2); System.Threading.Thread.Sleep(300); mouse_event(2, 0, 0, 0, IntPtr.Zero); System.Threading.Thread.Sleep(80); mouse_event(4, 0, 0, 0, IntPtr.Zero); said += "-> clicked at " + (r.L + r.Ri) / 2 + "," + (r.T + r.B) / 2; }
      else { PostMessageW(b, 0xF5, IntPtr.Zero, IntPtr.Zero); said += "-> pressed"; } } return true; }, IntPtr.Zero); return said; }
  [StructLayout(LayoutKind.Sequential)] struct R { public int L, T, Ri, B; } [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out R r); [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr h); [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y); [DllImport("user32.dll")] static extern void mouse_event(uint f, uint x, uint y, uint d, IntPtr e); }
'@
Get-Process $Name -ErrorAction SilentlyContinue | ForEach-Object { [I]::Next($_.Id) }`);
    spawn(path.join(work, `${file}.exe`), [], { detached: true, stdio: 'ignore' }).unref(); await sleep(2500); let last = '';
    for (let i = 0; i < 30; i++) { picture(`install-${which}-${i % 8}`); const said = pwsh(`& '${script}' -Name '${file}'`); if (said && said !== last) log(`       ${which}: ${said.replace(/\s+/g, ' ').slice(0, 420)}`); last = said; if (!run('tasklist', '/fi', `imagename eq ${file}.exe`, '/fo', 'csv', '/nh').out.includes(file)) break; await sleep(1200); }
    // Its last page has "Run PageLamp" ticked.
    check('"Finish" ends the installer', !run('tasklist', '/fi', `imagename eq ${file}.exe`, '/fo', 'csv', '/nh').out.includes(file), last); await sleep(6000); picture(`installed-${which}`); log('       the installer started PageLamp:', String(!!pids().length)); if (pids().length) await quit();
  }
  const is = which === 'old' ? OLD : BUILD; check(`${is} is installed over it`, cli('--version') === `pagelamp ${is}`, cli('--version'));
};
const back = async () => {
  const settings = async () => { await (p.link ? p.link('Settings') : p.press('Settings')); await sleep(2000); return p.text(); };
  await start(); check('beta.1 has no switch for reminders', !(await settings()).includes(SWITCH)); await quit();
  await install('new'); await start0(); const news = await p.text(); log('     What\'s new, in full:', news.match(/What's new in[\s\S]*/)?.[0].replace(/\s*\n\s*/g, ' | ').slice(0, 1800) ?? 'NOT SHOWN'); picture('whats-new'); check("What's new names the reminders", /What's new in[\s\S]*Reminders/.test(news), news.slice(0, 400)); if (/What's new in/.test(news)) await p.press('Got it');
  await settings(); await p.press(SWITCH); await until('it to be on', () => p.on(SWITCH)); await sleep(3000); if (MAC) log('     answered:', ax('do', center(), 'PageLamp', 'Allow').out); check('reminders are on, the login item is there', loginItem().includes('--hidden'), loginItem()); await quit();
  await install('old'); const item = loginItem(); log('     the login item after going back:', item || 'NONE');
  // 13 hours later, a new deadline whose reminder is due: what does the login bring, what does it do by itself?
  log('     clock 13 hours on:', clockTo(new Date(Date.now() + 13 * 36e5))); calendar([['Reading quiz [DEMO101]', 21]]);
  if (item) { if (MAC) log('     launchd:', run('/bin/launchctl', 'bootstrap', `gui/${process.getuid()}`, LOGIN).all || 'loaded'); else log('     started:', pwsh("(Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{ CommandLine = (Get-ItemProperty 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Run').PageLamp }).ReturnValue"));
    await until('PageLamp', () => pids().length, 30000).catch(() => {}); await sleep(8000); picture('back-login'); log(`note  beta.1 started by the login item: ${pids().length} running, ${windows().length} windows`); }
  else { log('note  nothing starts at a login any more; the student opens beta.1'); await start(); close(); await sleep(2500); picture('back-closed'); log(`note  its window closed: ${pids().length} running, ${windows().length} windows`); }
  if (MAC && pids().length) log(`     its menu bar: ${ax('tree', pids()[0], 'menu').out.replaceAll('\n', ' ').slice(0, 600)}`);
  const came = await look('back-due', /Reading quiz/, 40000); log(`note  beta.1 ${came ? 'SENDS' : 'does not send'} what is due`); let synced = false; for (let i = 0; i < 12 && !synced; i++) { synced = cli('deadlines').includes('Reading quiz'); if (!synced) await sleep(5000); } log(`note  beta.1 ${synced ? 'synced' : 'did NOT sync'} by itself without a window`);
  if (pids().length) { const [pid] = pids(); if (MAC) run('/usr/bin/open', APP); else spawn(APP, [], { detached: true, stdio: 'ignore' }).unref(); await sleep(4000); log(`note  opened by the student: ${windows().length} windows, the same PageLamp: ${pids()[0] === pid}`); await attach(); await sleep(1500); if (/What's new in/.test(await p.text())) await p.press('Got it'); log(`note  a switch for reminders in beta.1's Settings: ${(await settings()).includes(SWITCH)}`); picture('back-settings'); close(); await sleep(2500); log(`note  closed again: ${pids().length} running, ${windows().length} windows`); if (pids().length) await quit(); }
  await install('new'); log('     the login item after installing this build again:', loginItem() || 'NONE'); await start(); log('     Settings says:', (await settings()).split('\n').filter((l) => /tray|log in|login/i.test(l)).join(' | ')); check('reminders are still on', await p.on(SWITCH)); picture('again-settings'); await p.press(SWITCH); await sleep(2500);
  check('turned off there, the login item is gone', !loginItem(), loginItem()); close(); await until('it to end', () => !pids().length, 15000).catch(() => {}); check('and closing the window ends PageLamp', !pids().length, JSON.stringify(pids()));
};
// ----- what PageLamp costs
const family = () => { // [pid, name] of PageLamp and of the page's processes
  if (LINUX) return run('sh', '-c', "ps -eo pid=,args= | grep -E 'pagelamp-desktop|WebKit(Web|Network)Process' | grep -vE 'grep|WebDriver'").out.split('\n').filter(Boolean).map((l) => l.trim().split(/\s+/, 2));
  if (MAC) return run('sh', '-c', "ps -axo pid=,comm= | grep -E 'pagelamp-desktop$|com.apple.WebKit.(WebContent|Networking|GPU)$'").out.split('\n').filter(Boolean).map((l) => { const [id] = l.trim().split(/\s+/); return [id, l.trim().slice(id.length + 1).split('/').at(-1)]; });
  return JSON.parse(pwsh("@(Get-CimInstance Win32_Process | Where-Object { $_.Name -eq 'pagelamp-desktop.exe' -or ($_.Name -eq 'msedgewebview2.exe' -and $_.CommandLine -match 'pagelamp') } | ForEach-Object { ,@([string]$_.ProcessId, $_.Name) }) | ConvertTo-Json -Compress -Depth 3") || '[]').map((x) => (Array.isArray(x) ? x : x.value)); };
const read = (f) => { try { return fs.readFileSync(f, 'utf8'); } catch { return ''; } };
/** Memory in MB, CPU seconds, times woken so far, open handles; of one process. */
const of = (pid) => {
  if (LINUX) { const stat = read(`/proc/${pid}/stat`).split(') ').at(-1).split(' '); let woken = 0; try { for (const t of fs.readdirSync(`/proc/${pid}/task`)) woken += Number(read(`/proc/${pid}/task/${t}/status`).match(/^voluntary_ctxt_switches:\s+(\d+)/m)?.[1] ?? 0); } catch { /* gone */ }
    let handles = 0; try { handles = fs.readdirSync(`/proc/${pid}/fd`).length; } catch { /* gone */ } return [Number(run('sudo', 'cat', `/proc/${pid}/smaps_rollup`).out.match(/^Pss:\s+(\d+)/m)?.[1] ?? 0) / 1024, (Number(stat[11]) + Number(stat[12])) / 100, woken, handles]; }
  if (MAC) { const o = run('sudo', 'footprint', '-p', pid).out.match(/Footprint: ([\d.]+) (KB|MB|GB)/), t = run('ps', '-o', 'time=', '-p', pid).out.trim().split(/[:.]/).map(Number), top = run('top', '-l', '1', '-pid', pid, '-stats', 'pid,idlew').out.split('\n').at(-1).trim().split(/\s+/); return [o ? Number(o[1]) * { KB: 1 / 1024, MB: 1, GB: 1024 }[o[2]] : 0, (t.at(-3) || 0) * 60 + (t.at(-2) || 0) + (t.at(-1) || 0) / 100, parseInt(top[1], 10) || 0, Number(run('sh', '-c', `lsof -p ${pid} 2>/dev/null | wc -l`).out)]; }
  const x = JSON.parse(pwsh(`$p = Get-Process -Id ${pid}; $c = (Get-CimInstance Win32_PerfRawData_PerfProc_Thread -Filter "IDProcess=${pid}" | Measure-Object ContextSwitchesPersec -Sum).Sum; ConvertTo-Json -Compress @($p.PrivateMemorySize64, $p.TotalProcessorTime.TotalSeconds, $c, $p.HandleCount)`) || '[0,0,0,0]'); return [x[0] / 1048576, x[1], x[2], x[3]]; };
// Hours in the tray (HOURS, by default 5): every hour the clock goes 13 hours on, so an automatic sync and some reminders
// come due. What PageLamp and its page take, all processes together, every ten minutes; wake-ups while nothing is due.
const soak = async () => {
  const hours = Number(process.env.HOURS || 5), MIN = 60000 * Number(process.env.SCALE || 1), table = path.join(out, 'soak.tsv'); fs.writeFileSync(table, 'min\tprocesses\tmemory MB\tof PageLamp itself\tCPU s\twake-ups/s\thandles\tevent\n');
  const all = () => family().map(([pid, name]) => ({ pid, name, v: of(pid) })), sum = (list, i) => list.reduce((n, x) => n + x.v[i], 0), began = performance.now(), minutes = () => Math.round((performance.now() - began) / 60000);
  const measure = async (event) => { const a = all(), t = performance.now(); await sleep(MIN); const b = all(), secs = (performance.now() - t) / 1000, rate = b.reduce((n, x) => n + Math.max(0, x.v[2] - (a.find((y) => y.pid === x.pid)?.v[2] ?? x.v[2])), 0) / secs, self = b.filter((x) => /pagelamp/.test(x.name));
    log('       ', b.map((x) => `${x.name} ${x.pid}: ${x.v[0].toFixed(0)} MB, ${(Math.max(0, x.v[2] - (a.find((y) => y.pid === x.pid)?.v[2] ?? x.v[2])) / secs).toFixed(1)}/s, ${(x.v[1] - (a.find((y) => y.pid === x.pid)?.v[1] ?? x.v[1])).toFixed(2)} s CPU`).join(' · '));
    if (MAC && rate > 20 && !fs.existsSync(path.join(out, 'sample-0.txt'))) b.forEach((x, i) => run('sudo', 'sample', x.pid, '4', '-file', path.join(out, `sample-${i}.txt`)));
    const row = [minutes(), b.length, sum(b, 0).toFixed(0), sum(self, 0).toFixed(0), sum(b, 1).toFixed(1), rate.toFixed(1), sum(b, 3), event]; fs.appendFileSync(table, `${row.join('\t')}\n`); log(`     ${row.join('\t')}`); return row; };
  // A deadline every three hours for a fortnight: reminders after each step of the clock, and some between.
  calendar(Array.from({ length: 110 }, (_, i) => [`Task ${i + 1} [DEMO101]`, 26 + i * 3])); log(cli('sync').split('\n').at(-1));
  if (LINUX) await Promise.resolve(p.close()).catch(() => {}); if (MAC) ax('quit', pids()[0]); else for (const x of pids()) WIN ? run('taskkill', '/f', '/pid', x) : run('kill', x); await until('it to end', () => !pids().length, 20000); if (WIN) { run('taskkill', '/f', '/im', 'msedgewebview2.exe'); await sleep(1500); }
  if (MAC) run('/bin/launchctl', 'bootstrap', `gui/${process.getuid()}`, LOGIN); else spawn(APP, ['--hidden'], { detached: true, stdio: 'ignore' }).unref(); await until('PageLamp', () => pids().length, 30000); const [pid] = pids();
  log('     min\tprocesses\tmemory MB\tof PageLamp itself\tCPU s\twake-ups/s\thandles\tevent'); await sleep(5 * MIN); const first = await measure('begins'); let last = first; const synced = () => JSON.parse(cli('--json', 'status')).sources.map((x) => x.last_synced_at).sort()[0], times = new Set([synced()]);
  for (let h = 0; h < hours; h++) { for (let i = 0; i < 5; i++) { await sleep(9 * MIN); times.add(synced()); last = await measure('quiet'); if (pids()[0] !== pid) break; }
    if (h < hours - 1) { clockTo(new Date(Date.now() + 13 * 3600000)); await sleep(5 * MIN); await measure('after 13 hours'); } }
  check('the same PageLamp runs, without a window', pids().length === 1 && pids()[0] === pid && !windows().length, JSON.stringify([pid, pids(), windows()])); log(`     automatic syncs seen: ${times.size - 1} · reminders that the system has: ${(system().match(/Task \d+/g) ?? []).length}`);
  log(`     from ${first[2]} to ${last[2]} MB, ${first[5]} to ${last[5]} wake-ups a second, ${first[6]} to ${last[6]} handles, in ${last[0]} minutes, ${last[4]} s of CPU`);
};
// What PageLamp costs in ten minutes in which nobody asks it anything (macOS). Read once before and once after, with `top`
// alone: `footprint`, `lsof` and the command itself wake what they look at. HOW: tray, minimised, covered or open; hour: in
// the tray with some 55 rows under "This week", an hour after a sync that came past midnight.
const rest = async () => {
  const how = process.env.HOW || 'tray', MIN = 60000, quit1 = async () => { ax('quit', pids()[0]); await until('it to end', () => !pids().length, 20000); };
  const secs = (t) => t.split(':').reduce((n, x) => n * 60 + Number(x), 0);
  // Linux and Windows: how often a thread began to run again, which is more than the processor's own wake-ups.
  const look1 = () => { const f = family(); if (!MAC) return { at: performance.now(), of: Object.fromEntries(f.map(([id, name]) => { const [mem, cpu, woken] = of(id); return [id, { name, woken, cpu, mem: `${mem.toFixed(0)}M` }]; })) }; const rows = run('top', '-l', '1', '-stats', 'pid,idlew,time,mem', ...f.flatMap(([id]) => ['-pid', id])).out.split('\n').slice(-f.length).map((l) => l.trim().split(/\s+/)); return { at: performance.now(), of: Object.fromEntries(f.map(([id, name]) => { const x = rows.find((y) => y[0] === id) ?? []; return [id, { name, woken: parseInt(x[1], 10) || 0, cpu: secs(x[2] ?? '0'), mem: x[3] }]; })) }; };
  const ten = async (what, minutes = 10) => { const a = look1(); await sleep(minutes * MIN); const b = look1(), t = (b.at - a.at) / 1000; let w = 0, c = 0; const parts = Object.entries(b.of).map(([id, y]) => { const x = a.of[id] ?? { woken: y.woken, cpu: y.cpu, mem: '?' }; w += y.woken - x.woken; c += y.cpu - x.cpu; return `${y.name} ${((y.woken - x.woken) / t).toFixed(2)}/s ${(y.cpu - x.cpu).toFixed(2)} s ${x.mem}→${y.mem}`; }); log(`REST  ${what}: ${(w / t).toFixed(2)} wake-ups/s, ${c.toFixed(2)} s of CPU in ${minutes} min · ${parts.join(' · ')}`); };
  if (how === 'hour') { calendar(Array.from({ length: 110 }, (_, i) => [`Task ${i + 1} [DEMO101]`, 26 + i * 3])); log(cli('sync').split('\n').at(-1)); }
  if (how === 'tray' || how === 'hour') { if (LINUX) await Promise.resolve(p.close()).catch(() => {}); if (MAC) await quit1(); else { for (const x of pids()) WIN ? run('taskkill', '/f', '/pid', x) : run('kill', x); await until('it to end', () => !pids().length, 20000); } if (WIN) { run('taskkill', '/f', '/im', 'msedgewebview2.exe'); await sleep(1500); }
    if (MAC) run('/bin/launchctl', 'bootstrap', `gui/${process.getuid()}`, LOGIN); else spawn(APP, ['--hidden'], { detached: true, stdio: 'ignore' }).unref(); await until('PageLamp', () => pids().length, 30000); }
  if (how === 'minimised') { await p.press('Courses'); log('     minimised:', ax('minimise', pids()[0]).out); }
  if (how === 'covered') { await p.press('Courses'); spawn(path.join(work, 'cover'), [], { detached: true, stdio: 'ignore' }).unref(); }
  await sleep(3 * MIN); picture(`rest-${how}`);
  // Linux: which threads of PageLamp's own process they are.
  const threads = () => Object.fromEntries((LINUX ? fs.readdirSync(`/proc/${pids()[0]}/task`) : []).map((t) => { const x = read(`/proc/${pids()[0]}/task/${t}/status`); return [t, [x.match(/^Name:\s+(.*)/m)?.[1], Number(x.match(/^voluntary_ctxt_switches:\s+(\d+)/m)?.[1])]]; })), was = threads();
  await ten(`${how}, before a sync`, 5);
  if (LINUX) log('     by thread, a second:', Object.entries(threads()).map(([t, [name, n]]) => [name, (n - (was[t]?.[1] ?? n)) / 300]).filter(([, n]) => n > 0.01).sort((x, y) => y[1] - x[1]).map(([name, n]) => `${name} ${n.toFixed(2)}`).join(', '));
  // Thirteen hours on: the next look at what is due starts an automatic sync (in a window that is open, too).
  const synced = () => JSON.parse(cli('--json', 'status')).sources.map((x) => x.last_synced_at).sort().at(-1); let before = synced();
  if (how === 'hour') {
    const evening = new Date(); evening.setHours(23, 30, 0, 0); log('     the clock:', clockTo(evening)); await sleep(3 * MIN); // still the same day; then the night goes by in one step
    clockTo(new Date(Date.now() + 13 * 3600000)); await sleep(6 * MIN); log(`     sync: ${before} → ${synced()}`); await sleep(MIN); for (let i = 1; i <= 6; i++) await ten(`${how}, ${i * 10} min after the sync`);
    check('it is as it was, without a window', pids().length === 1 && !windows().length, JSON.stringify([pids(), windows()])); if (LINUX) return;
    if (MAC) run('/usr/bin/open', APP); else spawn(APP, [], { detached: true, stdio: 'ignore' }).unref(); await sleep(3000); await attach(); const here = await p.text(), day = (n) => new Date(Date.now() + n * 864e5).toLocaleDateString('en-US', { weekday: 'short', month: 'short', day: 'numeric' }), said = here.match(/\n\s*Tomorrow\s*\n[\s\S]*?(\w{3}, \w{3} \d+) at/)?.[1];
    check('opened after the night, "Tomorrow" is tomorrow', said === day(1), `${said} instead of ${day(1)}: ${here.slice(0, 900)}`); picture('hour-opened'); return;
  }
  for (let n = 1; n <= Number(process.env.HOURS ?? 1); n++) { clockTo(new Date(Date.now() + 13 * 3600000)); await sleep(6 * MIN); const now = synced(); log(`     sync ${n}: ${before} → ${now}`); before = now; await sleep(MIN); await ten(`${how}, after sync ${n}`); }
  check(how === 'open' ? 'it has its window' : 'it is as it was', pids().length === 1, JSON.stringify([pids(), windows()]));
};
// Windows: what grows in the waiting page, and whether it is garbage. The page is looked into every ten minutes, for HOURS.
const heap = async () => {
  // ROWS=few: the two deadlines there are; else 110, as in `soak`: some 55 rows under "This week".
  if (process.env.HOW !== 'few') { calendar(Array.from({ length: 110 }, (_, i) => [`Task ${i + 1} [DEMO101]`, 26 + i * 3])); log(cli('sync').split('\n').at(-1)); }
  await quit(); spawn(APP, ['--hidden'], { detached: true, stdio: 'ignore' }).unref(); await until('PageLamp', () => pids().length, 30000); await sleep(5 * 60000); await attach();
  log('     the page says:', await p.js("document.visibilityState + ' · hidden ' + document.hidden + ' · focus ' + document.hasFocus()")); await p.ask('Performance.enable');
  const one = async (what) => { const m = Object.fromEntries((await p.ask('Performance.getMetrics')).metrics.map((x) => [x.name, x.value])), total = family().reduce((n, [id]) => n + of(id)[0], 0), page = Math.max(...family().filter(([, name]) => /webview/.test(name)).map(([id]) => of(id)[0]));
    log(`     ${what}: all ${total.toFixed(0)} MB, the page ${page.toFixed(0)} MB · JS used ${(m.JSHeapUsedSize / 1048576).toFixed(1)} of ${(m.JSHeapTotalSize / 1048576).toFixed(1)} MB · nodes ${m.Nodes} · listeners ${m.JSEventListeners} · layouts ${m.LayoutCount} · styles ${m.RecalcStyleCount} · script ${m.ScriptDuration?.toFixed(2)} s`); };
  await one('at first'); for (let i = 1; i <= Number(process.env.HOURS || 1) * 6; i++) { await sleep(10 * 60000); await one(`${i * 10} min`); }
  await p.ask('HeapProfiler.collectGarbage'); await sleep(5000); await one('after the garbage was collected'); picture('heap');
};
const limit = setTimeout(() => { log('STOP  the time is up'); picture('stopped'); process.exit(1); }, (['soak', 'rest', 'heap'].includes(ANSWER) ? 345 : ['monday', 'back'].includes(ANSWER) ? 28 : 15) * 60000);
log(SYSTEM, os.release(), process.arch, `answer: ${MAC ? ANSWER : '-'}`); let failed;
for (const step of ANSWER === 'back' ? [seed, back] : ANSWER === 'image' ? [seed, image] : ANSWER === 'quiet' ? [seed, quiet] : ANSWER === 'heap' ? [seed, consent, heap] : ANSWER === 'soak' ? [seed, consent, soak] : ANSWER === 'rest' ? (process.env.HOW && !['tray', 'hour'].includes(process.env.HOW) ? [seed, start, rest] : [seed, consent, rest]) : ANSWER === 'monday' ? [seed, consent, monday] : ANSWER === 'gnome-locked' ? [seed, consent, locked] : [seed, consent, due, tray, login, hidden, click, update, locked, off]) {
  log(`--- ${step.name}`);
  // A step that can't go on is written down; the next ones are tried all the same.
  try { await step(); } catch (e) { failed = true; log('STOP ', step.name, e.stack?.split('\n').slice(0, 4).join(' ')); picture(`stopped-${step.name}`); if (step === seed) break; if (!pids().length) await start().catch(() => {}); }
}
clearTimeout(limit);
if (MAC) fs.writeFileSync(path.join(out, 'usernoted.txt'), run('/usr/bin/log', 'show', '--last', '12m', '--style', 'compact', '--predicate', '(process == "usernoted" OR process == "NotificationCenter") AND eventMessage CONTAINS[c] "pagelamp"').out.split('\n').slice(-400).join('\n'));
log(bad || failed ? `${bad} differ${failed ? ', a step stopped early' : ''}` : 'all ok'); process.exit(bad || failed ? 1 : 0);
