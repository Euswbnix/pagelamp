# 💡 PageLamp

**A reading lamp for your courses — so your AI app knows what you're learning.**

[![CI](https://github.com/Euswbnix/pagelamp/actions/workflows/ci.yml/badge.svg)](https://github.com/Euswbnix/pagelamp/actions/workflows/ci.yml)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)

> **v0.1.0 is the latest stable release.** It doesn't update itself: when a new version is out,
> install it from the [releases page](https://github.com/Euswbnix/pagelamp/releases/latest)
> (on macOS, open PageLamp once), then quit your AI app completely and open it again. Known issues
> in v0.1.0 — a wrong week for some Canvas terms, and old courses that keep syncing — have
> workarounds in the [release notes](https://github.com/Euswbnix/pagelamp/releases/tag/v0.1.0).
> v0.1.0 also keeps access parameters (such as `verifier=`) in the link addresses it stores and
> can pass them to your AI app; the pre-releases remove them.
>
> **Keep your own files out of PageLamp's download folder** (`files/` in its data folder). In v0.1.0
> and v0.3.0-alpha.1, a sync deletes files there that it doesn't know, and a new version of a course
> file replaces the copy you wrote in. Copy notes and annotated files somewhere else. With those
> versions, removing a Canvas source also deletes its download folders for good. And if you rename
> or move a course's folder in your course folder, or sync while its disk isn't connected, the sync
> can delete your settings for that course, also "No AI": your AI app can then read it.
> v0.3.0-alpha.2 fixes this, and more: see "Problems in earlier versions" in its [release
> notes](https://github.com/Euswbnix/pagelamp/releases/tag/v0.3.0-alpha.2).
>
> **v0.3.0-beta.2 is a pre-release for testers.** It isn't finished and it can have bugs. Get it
> from its own [release page](https://github.com/Euswbnix/pagelamp/releases/tag/v0.3.0-beta.2): the
> "latest release" links on this page lead to v0.1.0, and v0.1.0 won't offer it. Read its release
> notes first. It moves your data to a format that versions before v0.3.0-alpha.4 can't open, it
> syncs by itself, and it reads more of a Canvas course. In this README, **(v0.3)** marks text about
> the pre-releases, **(alpha.3)**, **(alpha.4)** and **(beta.1)** what they have since that version,
> and **(beta.2)** what is new in v0.3.0-beta.2.
>
> Please [report anything odd](https://github.com/Euswbnix/pagelamp/issues/new/choose).

![PageLamp demo](docs/assets/demo.gif)

PageLamp keeps a local, searchable picture of your courses — which week each course is in, this
week's materials, upcoming deadlines — and hands it to the AI app you already use (Claude Desktop,
Claude Code, Codex, or ChatGPT desktop in Work/Codex mode) through
[MCP](https://modelcontextprotocol.io). Ask *"What's happening in my courses this week?"*,
*"Explain this week's lecture and cite the slides"*, or *"Make me a study plan for the next two
weeks"* — without re-uploading anything.

[中文说明 ↓](#中文说明)

## Principles

- **Local-first.** Your course data lives in a database on your computer. There is no PageLamp
  server online (its MCP server runs only on your computer, started by your AI app), no account,
  and nothing is collected. See [PRIVACY.md](PRIVACY.md).
- **Your AI, your account.** Your own AI app reads your local course data when you ask it something.
  **(alpha.3)** PageLamp can also call an AI model itself, only when you start it and with a model
  you set up: to read a course's dates from the syllabus and, **(alpha.4)** to write a study plan or
  a weekly note and to explain a week's materials. **(beta.1)** One thing can start by itself, and
  only if you turn it on: the weekly note on Mondays. That takes an API key of
  your own from a provider, which bills you for the use, or a model on your computer, which is free
  (Ollama or LM Studio). A model in the cloud gets a course's materials only after you have answered
  that this is allowed for the course; a study plan and a weekly note send titles and dates, never
  the materials' text. Keys are kept in your system keychain. v0.1.0 to v0.3.0-alpha.2 have no
  feature that calls a model; in v0.3.0-alpha.2 only the command `pagelamp ai test` sends one
  something, a tiny test request without course data. PageLamp never resells or pays for AI usage,
  and never reads, stores or sends the credentials (passwords or tokens) you use to sign in to your
  AI account.
- **Read-only and learning-first.** PageLamp only reads: it never submits or posts anything, and
  it never asks Canvas to mark anything. Reading can still leave a mark: as far as we can tell,
  Canvas may count a page PageLamp reads, or a file you ask it to download, as viewed by you
  ([what Canvas may record](#canvas-access-tokens)). Of a Canvas assignment or quiz it keeps only
  the title, due date and link. It tells your AI app to tutor, cite its sources and respect each
  course's AI policy — and for courses you mark "No AI", it doesn't share the materials.
- **Not tied to one LMS.** A course folder plus your LMS's calendar feed (iCal) works with most
  systems. If your school uses Canvas, you can also sync from it with a personal access token you
  create in Canvas ([how](#canvas-access-tokens)).

## Install

### Desktop app (recommended)

Download the installer for your system from the
[latest release](https://github.com/Euswbnix/pagelamp/releases/latest): for macOS the `.dmg`
(`aarch64` = Apple silicon, `x64` = Intel), for Windows the `-setup.exe` (or the `.msi`), for
Linux the `.deb`, `.rpm` or `.AppImage` (Windows and Linux: x86_64 only). The desktop app includes
the `pagelamp` command-line tool your AI app needs.

**Pre-release (v0.3.0-beta.2).** Download it from the [v0.3.0-beta.2 release
page](https://github.com/Euswbnix/pagelamp/releases/tag/v0.3.0-beta.2). Its files differ from
v0.1.0's: macOS has one `.dmg` for Apple silicon and Intel (`universal`), and Windows has only the
`-setup.exe` (no `.msi`). Installer names say `0.3.0`; the app says `0.3.0-beta.2`. The notes
below apply to it too. Once installed, it looks for a new version once a day (you can turn that
off). Nothing is installed until you choose to; a copy installed from the `.deb` or `.rpm` gets a
link to the new version's page instead. To go back to an older version, follow "Going back" in the
pre-release's release notes.

- **macOS:** open the `.dmg` and **drag PageLamp into Applications**, then open it from there —
  your AI app is pointed at that location, so don't run PageLamp from the disk image or Downloads.
  The app is signed with a Developer ID and notarized by Apple, so it opens like any other app: the
  first time, macOS asks whether to open an app downloaded from the internet — click **Open**.
- **Windows:** the installers, the app and the `pagelamp.exe` inside it are signed (Azure Artifact
  Signing), so Windows shows the maintainer as the verified publisher. SmartScreen may still show
  "Windows protected your PC" for a new release until the signing certificate has built up
  reputation: click **More info**, check that the publisher shown is the maintainer — the same
  verified publisher on every PageLamp release, not "Unknown publisher" ([how to
  check](SECURITY.md#verifying-downloads)) — then click **Run anyway**. The `-setup.exe` installs
  for your account only (no administrator rights needed). One exception for the pre-release: if
  you installed v0.1.0 from the `.msi`, installing over it may need an administrator's permission.
  Nobody has tried that path by hand yet. Read "Installing" in the
  [notes of v0.3.0-alpha.1](https://github.com/Euswbnix/pagelamp/releases/tag/v0.3.0-alpha.1)
  first, but take the installer from the v0.3.0-beta.2 page. Afterwards copy the setup from
  *Connect your AI app* into your AI app again.
- **Linux:** the `.deb`/`.rpm` also install `pagelamp` as `/usr/bin/pagelamp`. The `.AppImage` runs
  the app, but your AI app can't use the `pagelamp` inside it (the AppImage moves to a new place
  every time it starts) — use the `.deb`/`.rpm` or the command-line archive for that. Linux
  packages aren't code-signed: check them against `SHA256SUMS`
  ([how](SECURITY.md#verifying-downloads)). On Linux, saving a Canvas token or calendar-feed link
  (in the app or the command-line tool) needs a desktop keyring (GNOME Keyring or KWallet); course
  folders work without one.

On macOS and Windows the desktop app doesn't add `pagelamp` to your PATH. You don't need it to
connect your AI app — *Connect your AI app* shows the full path. To run the `pagelamp …` commands
in this README, use that full path — on macOS, for example,
`/Applications/PageLamp.app/Contents/MacOS/pagelamp doctor`.

### Command-line tool only

**From a release.** Download the archive for your system from the
[latest release](https://github.com/Euswbnix/pagelamp/releases/latest), unpack it, and put
`pagelamp` (`pagelamp.exe` on Windows) in a folder on your PATH (e.g. `~/.local/bin`). On macOS the
binary is signed and notarized; macOS checks that with Apple the first time it runs, so be online
for that first run. On Windows `pagelamp.exe` is signed. Check with `pagelamp --version`. On
Linux, saving a Canvas token or calendar-feed link needs a desktop keyring (GNOME Keyring or
KWallet); course folders work without one.

**From source.** You need Rust 1.90 or newer ([rustup.rs](https://rustup.rs)) and a C compiler
(Xcode Command Line Tools on macOS, Visual Studio Build Tools on Windows, `build-essential` on
Linux). On Windows also install NASM, or set `AWS_LC_SYS_PREBUILT_NASM=1`. Then:

```bash
git clone --branch v0.1.0 https://github.com/Euswbnix/pagelamp
cd pagelamp
cargo install --path apps/pagelamp-cli --locked
```

This builds the released version (use the tag of the latest release, or `v0.3.0-beta.2` for the
pre-release) and installs `pagelamp` into `~/.cargo/bin`. The pre-release and `main`, the
development branch, move your database to a newer format that older versions of the app can't open
(a backup is kept next to it).

## Quick start

1. **Put your course files in one folder**, one sub-folder per course. Week folders help PageLamp
   tell which week each course is in:

   ```
   Courses/
     CHEM101 General Chemistry/
       course.toml          ← optional: term_start = 2026-09-08
       Week 1/  lecture01.pdf  notes.md
       Week 2/  lecture02.pptx
     MATH102 Calculus II/
       Week 1/ …
   ```

   PDF, PowerPoint (`.pptx`), Word (`.docx`), Jupyter notebooks, Markdown, text, HTML and source
   code are indexed. Older `.ppt`/`.doc` files and scanned PDFs without a text layer are listed but
   not searchable.

2. **Add your calendar feed** for deadlines (optional): in Canvas, open **Calendar → Calendar Feed**
   and copy the link; other LMSs call it "export calendar" or iCal. It's private — PageLamp keeps it
   in your system keychain.

3. **Add them and sync** — in the desktop app's onboarding, or:

   ```bash
   pagelamp folder add ~/Courses --term-start 2026-09-08
   pagelamp ical add            # paste the feed link when asked (optional)
   pagelamp canvas add --base-url https://canvas.school.edu   # optional, your own token only
   pagelamp sync
   pagelamp courses
   ```

4. **Connect your AI app.** Open *Connect your AI app* in the desktop app, or, with the
   command-line tool, run `pagelamp mcp-config claude-desktop` (also `claude-code`, `codex`, or
   `generic` for any other MCP client that can start a local server), and follow the steps. For
   Claude Desktop, **quit it completely before editing its config file** — it saves over the file
   when it quits, so changes made while it's open are lost.
   Then restart your AI app and ask: *"Using PageLamp, where is each of my courses this week?"*

| AI app | How it connects | Plans |
|---|---|---|
| Claude Desktop | local MCP server in `claude_desktop_config.json` | as far as we know, every Claude plan, including Free; on Team, Enterprise and Education plans an admin may have turned extensions off |
| ChatGPT desktop (Work/Codex mode), Codex CLI | `[mcp_servers.pagelamp]` in `~/.codex/config.toml` | the ChatGPT plans that include Codex (see OpenAI's plans page; limits vary by plan) |
| Claude Code | the `claude mcp add …` command printed by `pagelamp mcp-config claude-code` | as far as we know, a paid Claude plan (Pro or higher; not Free) |

This table is about your own AI app reading PageLamp over MCP; PageLamp doesn't run any of these
apps. Plans are set by each vendor and can change — check their plans pages.

### Canvas access tokens

To sync straight from Canvas, create a personal access token in Canvas:

1. In Canvas, open **Account → Settings**, scroll to **Approved Integrations** and click
   **+ New Access Token**.
2. Fill in the purpose (e.g. "personal study planner, read-only") and pick an expiry date. Canvas
   shows the longest expiry it allows.
3. Click **Generate Token** and copy the token right away: Canvas shows it only once.
4. In PageLamp, open **Sources & sync → Add source → Canvas access token**, enter your Canvas address
   (the address you open Canvas at, e.g. `https://canvas.school.edu`) and paste the token. With the
   command-line tool, `pagelamp canvas add --base-url https://canvas.school.edu` asks for it.
   PageLamp checks the token with Canvas, then stores it in your system keychain.

If you don't see **+ New Access Token**, your school has turned off student tokens — use the course
folder + calendar feed instead. The token acts as you in Canvas, so keep it to yourself. When it
expires, create a new one and use **Replace token** on the source; to end PageLamp's access, delete
the token on the same Canvas page.

Canvas sync never downloads files unless you ask, because downloads can count as "viewed" in
module requirements. Canvas may record a sync like any other access: as far as we know, your
course access report (which instructors can see) may list each area PageLamp reads — modules,
pages, assignments, files and announcements — plus each page it reads, and a sync may refresh
the "Last Activity" time shown for you in the course. We can't see Canvas's records.

Paragraphs marked (v0.3) describe the pre-releases since v0.3.0-alpha.1. v0.1.0, the latest stable
release, reads less of a course (only the pages its Pages list or its modules name: it follows no
links, has no rule for pages a module asks you to view, and keeps no list of what it didn't read),
and it never syncs by itself. What is marked (alpha.3) comes with v0.3.0-alpha.3,
and (alpha.4) with v0.3.0-alpha.4.

(v0.3) What PageLamp reads of a course: its modules, the pages and files its lists show, the page
its Home shows, and the pages of the same course that those texts, the syllabus and announcements
link to (one step, within limits). Files that are linked are listed; like any other file, they are
downloaded only when you ask. A page that Canvas lists with a change date is read only when it is
new or has changed. (Once after the update to v0.3, an unchanged page is read again in a course
that doesn't show its Files list, to find the files it links to.) A page PageLamp has no change
date for (in a course that doesn't show its Pages list: the Home page, the pages its modules name,
and linked pages) is read again each time you press Sync or run `pagelamp sync`, and by an
automatic sync at most once a day. PageLamp doesn't ask for a course's Pages list or Files list
when the course doesn't show it. Assignments and quizzes stay title, due date and link.

(alpha.3) After an update that reads tables better, the next full sync reads some unchanged pages
once more: at most four of each course, those that its dates are read from. It may be an automatic
sync while you are at the app (see below), also when the page was read less than a day ago. A page
it can't get then is asked for once more by the full sync after it.

(v0.3) PageLamp doesn't read a page that a module asks you to view until you have viewed it in
Canvas: as far as we can tell, reading it for you could mark it as viewed. In two cases it can't
know beforehand: the first time it reads a course's Home page, and when a link uses another
address of such a page. If it opened one, the sync says so, and it doesn't read that page again until you
have viewed it. v0.1.0 has no such rule: it reads every page of a module.

(v0.3) What PageLamp didn't read of a course is recorded with a reason. `pagelamp sync` shows what
it found through links and how many things it couldn't read; your AI app gets the list with the
reasons and is told not to guess at it.

(v0.3) While the PageLamp app is running it also syncs by itself, twice a day unless you choose
once a day or off. With nobody at the app it checks your token and asks Canvas only for your
course list (with each course's syllabus), your deadlines and your courses' announcements; it
makes no request for a course's modules, pages, file list or assignments. The full sync described
above runs when you start a sync. It also runs by itself when the last full sync is old enough (or
a newly found course is waiting for its first full sync) and you are at the app: you open
PageLamp, come back to its window and click or type (scrolling doesn't count), close "What's new" after an update,
or change the automatic sync setting (*Sources & sync → Automatic sync*). A window that only comes
to the front doesn't count. An automatic sync never downloads files.

### Course AI policies

Many universities don't allow generative AI in a course unless the instructor permits it — check
your syllabus. Record each course's policy in PageLamp (`pagelamp course policy CHEM101
learning-aid`, or the course's *AI policy* tab; values: `unknown`, `prohibited`, `learning-aid`,
`allowed-with-citation`, `unrestricted`). Your AI app sees it and adjusts; for courses marked
`prohibited` ("No AI"), PageLamp doesn't share the materials' text — titles, deadlines and your
study plan stay available for planning. You can also turn sharing off for any course
(`pagelamp course ai-access CHEM101 off`, or the switch on the course's *AI policy* tab).

**(alpha.3)** PageLamp's own syllabus reading follows the same two settings. For a model in the
cloud it also asks, for each course, whether the course's materials may be shared with AI services,
and sends nothing until you answer *Yes, it's allowed*. That is a question of its own: a course can
allow AI and still not allow its slides to be uploaded. If you don't know, ask your instructor.
**(alpha.4)** An explanation of a week follows the same rules. A study plan and a weekly note are made
from titles and dates alone, so they cover all your visible, active courses, also one marked
"No AI".

### Course dates from the syllabus (alpha.3)

On a course's *Timeline* tab, PageLamp proposes the first and last day of classes, the breaks, the
exam period and the day of the final exam it finds in the syllabus, schedule and announcements, each
with the words it comes from. Nothing changes until you accept a proposal, so compare the dates with
your outline first.

- **Without AI:** PageLamp looks after each sync by itself, or when you press *Find dates without
  AI*. It happens on your computer, is free and sends nothing. It reads fewer ways of writing dates.
- **With AI:** *Read the syllabus with AI*, or *Read syllabi with AI* on the *Courses* page for
  several courses. Set up a model first under *Settings → AI models*. PageLamp shows an estimate of
  the cost before you start, and asks before a reading goes over your monthly budget (5 US dollars
  unless you change it); it can do neither for a model it has no price for. AI can be wrong.
  [PRIVACY.md](PRIVACY.md) says what is sent, and to whom.
- **With your own AI app (alpha.4):** ask it to read the course's dates. It sends them to PageLamp with
  the words they come from, and PageLamp keeps only the dates that those words state.
- **By hand:** *Course dates* on the same tab has the breaks, the end of exams, the day of the final
  exam and a second part for full-year courses.

### Deadlines (beta.1)

*Deadlines* in the sidebar lists the open deadlines of all your courses by day, for the next 30 days
or 120, with the exams of the next 30 days above them.

- Tick a deadline off when it is done. You can also do that under *This week* and on a course's
  *Deadlines* tab. What Canvas's planner says you handed in counts as done too. Ticking something
  off in PageLamp changes nothing in Canvas.
- Below the open ones, two folded lists hold what is past and not ticked, and what is done.
- *Save as calendar file…* writes your open deadlines, the exams ahead and your study plan's tasks to
  a file for your calendar app. The file is a copy: it doesn't change when your deadlines do.

### Plans, explanations and weekly notes (beta.1)

PageLamp can write these with a model you set up under *Settings → AI models*; you choose one for
each of them there. You don't need any of it: your own AI app reads your courses as before.

- **A study plan:** *Plan with PageLamp…* beside *Your study plan* on the *Courses* page. You get a
  draft, and nothing changes until you press *Use this plan*. Tick its tasks off as you finish them.
- **An explanation of a week:** the *Explain* tab of a course. It names the pages that each point
  comes from, and leaves out materials that look like graded work.
- **A weekly note:** *Write my weekly note* on the *Courses* page writes a few sentences on the next
  days and what to focus on. *Settings → Weekly note* can have it written by itself once each Monday,
  with your own API key or a model on your computer. That is off until you turn it on.

PageLamp shows an estimate of the cost before you start, and asks before a run goes over your monthly
budget; it can do neither for a model it has no price for. What it writes says that it is
AI-generated. AI can be wrong. [PRIVACY.md](PRIVACY.md) says what is sent, and to whom.

### Reminders (beta.2)

PageLamp can remind you two days and one day before a deadline, sum up your week once a week, and say
what your study plan has for today. All of it is off until you say yes, after the first sync or under
*Settings → Reminders*.

- Reminders come only while PageLamp runs. So with them on, closing the window keeps it in the tray
  (on a Mac, in the menu bar), and it starts there when you log in. *Quit PageLamp* in the tray's
  menu ends it.
- They are notifications of your system, which can hold them back: a Mac asks you once whether
  PageLamp may send them, and "do not disturb" silences them. So what was sent is also listed in
  PageLamp, under *Since you last opened PageLamp*, until you press *Got it*.
- On a Mac, move PageLamp to your Applications folder first. It can't start by itself from the disk
  image.

### On the command line (alpha.4)

- `pagelamp deadlines` lists your open deadlines, numbered, and the exams of the same days. `--done 2`
  marks the second one done.
- `pagelamp export ics --out pagelamp.ics` writes the calendar file.
- `pagelamp remind` prints the reminders that are due, and nothing when none is. `--digest` prints
  your week. What it printed, the app doesn't send as a notification again.
- `pagelamp plan`, `pagelamp note` and `pagelamp explain <course>` write a study plan, a weekly note
  and an explanation of a week's materials. Choose a model for each first, in the app or for example
  with `pagelamp ai use study-plan <provider> <model>`. `pagelamp ai estimate --feature study-plan`
  shows what a run can cost at most.

**(beta.1)** On a Mac, the app and the `pagelamp` inside it can both read the tokens, links and keys
that you add. For those that an earlier version stored, and for a `pagelamp` you installed on its own,
macOS can still ask for the password of your login keychain. Adding the token, link or key again in
the app ends that for the app and the `pagelamp` inside it. **(beta.2)** PageLamp never brings up
that question by itself: an automatic sync leaves such a source out and says that it is waiting for
you.

## Troubleshooting and reporting problems

**Desktop app:** *Settings → Help & feedback → Copy diagnostic report* shows you the report first;
check it, then paste it into a [GitHub issue](https://github.com/Euswbnix/pagelamp/issues/new/choose).
If PageLamp closed unexpectedly, the next launch offers the same button.

**Command line:** `pagelamp doctor` checks your setup (data folder, database, keychain, sources,
AI apps). `pagelamp report --out pagelamp-report.md` writes a report to attach to an issue — read
it first. Reports contain your PageLamp version, OS, setup checks and recent log lines; course names
are replaced by "Course 1", "Course 2", and tokens, calendar-feed links and course text are removed.
After `pagelamp sync -v` (see below) a report can also have names of files and pages and Canvas
course IDs in it: take out what you don't want to share.

**Logs** stay on your computer, in the `logs/` folder of your data folder (kept for 7 days) — open
it with *Settings → Help & feedback → Open logs folder*, or see the path printed by `pagelamp doctor`.
If your AI app can't reach PageLamp, also check the AI app's own logs — for Claude Desktop on macOS:
`~/Library/Logs/Claude/mcp.log` and `~/Library/Logs/Claude/mcp-server-pagelamp.log`.

### Canvas sync

If a Canvas sync fails or looks incomplete, run it again with diagnostics:

```bash
pagelamp sync -v
```

(or set `PAGELAMP_LOG=debug`). You'll see one line per Canvas request — for example
`GET /api/v1/courses/1234/modules → 200 (85 ms, rate limit remaining 690)` — plus Canvas's own error
message when a request fails. At the end, a per-course summary shows what was read.

- **"Canvas rejected the access token"** — the token expired or was revoked. Create a new one
  (Canvas: Account → Settings → Approved Integrations → + New Access Token) and run
  `pagelamp sources update-secret <source id>` (see `pagelamp sources`), or use *Replace token* in the
  desktop app.
- **"… not available (not available to you in Canvas)"** — that part of the course is hidden from
  students (for example the Files tab). PageLamp uses what is visible and keeps what it already has.
- **"Canvas kept throttling requests"** — wait a few minutes and sync again.

**Never paste** your Canvas access token, your calendar feed link, or copies of course materials into
an issue — even if something seems to be missing from the report.

## How it works

```
your AI app (Claude Desktop / Claude Code / Codex / ChatGPT desktop in Work/Codex mode)
        │  local MCP (stdio)
        ▼
pagelamp mcp  ──reads──▶  pagelamp.db (on your computer)  ◀──writes── pagelamp sync
                                                               ▲
                              course folder · calendar feed · Canvas (read-only)
```

`pagelamp mcp` never connects to Canvas or the internet: it reads the database on your computer.
It writes to it when your AI app asks it to save something for you (a study plan or, (alpha.4), a
calendar proposal), and once after an update, to move your data to the new format and (v0.3) to
clean stored link addresses. Syncing is a separate step (with your own token for Canvas): you start
it, or (v0.3) the PageLamp app does while it runs, under your setting. The MCP server gives your AI
app no way to start a sync. (v0.3) It also tells your AI app not to run one for you. v0.1.0 doesn't
tell it that, so an AI app that can run commands could run `pagelamp sync` itself.

- `crates/` — Rust core: data model and SQLite store, text extraction, Canvas / folder / iCal
  sources, the MCP server, the shared layer the command-line tool and apps call, and access to AI
  models (`pagelamp-llm`).
- `apps/pagelamp-cli` — the `pagelamp` command.
- `apps/desktop` — Tauri 2 + React desktop app (the one in the releases).
- `apps/macos` — native macOS app, a developer preview that isn't in the releases.
- `docs/` — [architecture](docs/ARCHITECTURE.md) and design notes.

## Roadmap

- **v0.1** (released September 2026): your AI app reads your courses over MCP; signed builds for
  macOS and Windows.
- **v0.3.0-beta.2** (pre-release): reminders as notifications, with PageLamp in the tray (on a Mac,
  in the menu bar) and started when you log in, if you turn them on; and no password question of your
  system by itself any more. Its [release
  notes](https://github.com/Euswbnix/pagelamp/releases/tag/v0.3.0-beta.2) say what it can't do.
- **v0.3.0-beta.1** (pre-release): a page for your deadlines, which you can tick off and save as a
  calendar file, and the app's screens for study plans, explanations and weekly notes written with a
  model you set up. Its [release
  notes](https://github.com/Euswbnix/pagelamp/releases/tag/v0.3.0-beta.1) say what it can't do.
- **v0.3.0-alpha.4** (pre-release): on the command line, deadlines you can mark done, a calendar file
  for your calendar app, reminders, and study plans, weekly notes and explanations written with a
  model you set up; and your own AI app can propose a course's dates. Its [release
  notes](https://github.com/Euswbnix/pagelamp/releases/tag/v0.3.0-alpha.4) say what it can't do.
- **v0.3.0-alpha.3** (pre-release): course dates from the syllabus, found without AI or read with a
  model you set up; breaks, exams and a second part in the dates form. Its [release
  notes](https://github.com/Euswbnix/pagelamp/releases/tag/v0.3.0-alpha.3) say what it can't do.
- **v0.3.0-alpha.2** (pre-release): removing finished courses, with undo; courses of one term count
  the same weeks (so far only at one school); your AI app gets times in your local time; and fixes
  for lost files and settings.
- **v0.3.0-alpha.1** (pre-release): automatic updates, automatic sync, course weeks that follow
  the real teaching dates, finished courses grouped under "Past courses", a wider and more
  careful reading of Canvas with a list of what wasn't read, and a new look.
- **Next, until v0.3.0:** fixes for what testers find in the pre-releases. Connecting your own AI app
  over MCP stays available.

PageLamp's own AI features use your API key or a model on your computer; they don't run on a ChatGPT
plan. To use a ChatGPT plan with PageLamp, connect Codex or ChatGPT desktop as your AI app over MCP
(see the table above). A Claude plan isn't offered for them either; it would be only if Anthropic
confirms in writing that it's allowed. Plans can change before a release — the
[CHANGELOG](CHANGELOG.md) lists what is already done.

## Contributing

Bug reports, ideas and pull requests are welcome — see [CONTRIBUTING.md](CONTRIBUTING.md).
Security issues: see [SECURITY.md](SECURITY.md).

## 中文说明

> v0.1.0 是 PageLamp 目前最新的正式版本，还不会自动更新：有新版本时从 [Releases](https://github.com/Euswbnix/pagelamp/releases/latest) 下载安装（macOS 上先打开一次 PageLamp），然后完全退出并重新打开你的 AI 应用。v0.1.0 的已知问题（部分 Canvas 学期周数不对、往期课程仍被同步）及临时解决办法见[发布说明](https://github.com/Euswbnix/pagelamp/releases/tag/v0.1.0)。v0.1.0 还会把链接地址里的访问参数（例如 `verifier=`）存进数据库，并可能交给你的 AI 应用；预发布版本已去掉这些参数。
>
> **不要把自己的文件放在 PageLamp 的下载文件夹里**（数据文件夹中的 `files/`）。在 v0.1.0 和 v0.3.0-alpha.1 中，同步会删除那里它不认识的文件；课程文件有新版本时，新文件会直接覆盖你写过批注的那份。请把笔记和批注过的文件另存到别处。在这两个版本中，移除 Canvas 来源还会把它的下载文件夹永久删除；重命名或移动课程文件夹里某门课的子文件夹，或者在它所在的磁盘没有连接时同步，可能会删除你为这门课做的设置，包括「禁止使用 AI」，之后你的 AI 应用就能读到它的资料。v0.3.0-alpha.2 修复了这些问题和另外几个问题，见它的[发布说明](https://github.com/Euswbnix/pagelamp/releases/tag/v0.3.0-alpha.2)里的“Problems in earlier versions”一节。
>
> v0.3.0-beta.2 是给测试者用的预发布版本，还没有做完，可能有问题。请到它自己的[发布页](https://github.com/Euswbnix/pagelamp/releases/tag/v0.3.0-beta.2)下载：本页的 Releases 链接指向 v0.1.0，v0.1.0 也不会提示你更新到它。安装前请先读它的发布说明：它会把你的数据改成 v0.3.0-alpha.4 之前的版本都打不开的格式，会自己同步，读取 Canvas 课程的范围也更大。下文标有（v0.3）的内容讲的是预发布版本，标有（alpha.3）、（alpha.4）和（beta.1）的从对应的版本开始有，标有（beta.2）的是 v0.3.0-beta.2 新增的内容。v0.1.0 读得更少：只读“页面”列表和模块里列出的页面，不跟随链接，没有“模块要求查看”的规则，不记录没读到的部分，也不会自己同步。

PageLamp（"读书灯"：为每门课点一盏读书灯）把你的课程——每门课讲到第几周、本周材料、截止日期——整理成一份**存在你电脑上**的课程知识库，
再通过 MCP 交给你已经在用的 AI 应用（Claude Desktop、Claude Code、Codex，或 ChatGPT 桌面版的 Work/Codex 模式）。它只读：从不提交或发布任何东西，也从不要求 Canvas 标记任何东西。但读取本身可能留下记录：就我们所知，PageLamp 读取的页面、你让它下载的文件，Canvas 可能会算作你已查看（见下文“Canvas 访问令牌”）。它
也从不为了解题去抓取作业要求；会提醒 AI 以辅导为主、标注出处，并遵守每门课的 AI 政策。

**安装**：从 [Releases](https://github.com/Euswbnix/pagelamp/releases/latest) 下载对应系统的安装包（macOS 的 `.dmg`：`aarch64` 对应 Apple 芯片，`x64` 对应 Intel；Windows 的 `-setup.exe`）。
macOS 请先把 PageLamp **拖进「应用程序」文件夹**再打开（AI 应用会指向这个位置，不要直接在磁盘映像或「下载」里运行）。
macOS 版已用 Developer ID 签名并经过 Apple 公证，可以直接打开（第一次打开时 macOS 会问是否打开从互联网下载的应用，点「打开」即可）；Windows 版的安装包、应用和其中的 `pagelamp.exe` 也已签名（Azure Artifact Signing）。新版本刚发布时 SmartScreen 仍可能提示「Windows 已保护你的电脑」（签名证书还在积累信誉）：先点「更多信息」，确认显示的发布者是维护者本人、与以往 PageLamp 版本相同（而不是「未知发布者」，核对方法见 [SECURITY.md](SECURITY.md#verifying-downloads)），再点「仍要运行」。
Linux 请用 `.deb`/`.rpm`（会同时安装 `/usr/bin/pagelamp`）；`.AppImage` 能运行应用，但 AI 应用用不了里面的 `pagelamp`。Linux 包没有代码签名，请用 `SHA256SUMS` 核对（[方法](SECURITY.md#verifying-downloads)）；保存 Canvas 令牌或日历订阅链接需要 GNOME Keyring 或 KWallet。

**预发布版本（v0.3.0-beta.2）**：从 [v0.3.0-beta.2 发布页](https://github.com/Euswbnix/pagelamp/releases/tag/v0.3.0-beta.2)下载。文件和 v0.1.0 不同：macOS 只有一个 `.dmg`（`universal`，Apple 芯片和 Intel 通用），Windows 只有 `-setup.exe`（没有 `.msi`）。如果你的 v0.1.0 是用 `.msi` 安装的，覆盖安装时可能需要管理员权限；这种情况我们还没有亲手试过，请先读 [v0.3.0-alpha.1 发布说明](https://github.com/Euswbnix/pagelamp/releases/tag/v0.3.0-alpha.1)里的“Installing”一节，但安装包要从 v0.3.0-beta.2 的发布页下载。装好后，请从「连接 AI 应用」重新复制一次设置到你的 AI 应用。安装包文件名里写的是 `0.3.0`，应用里显示的是 `0.3.0-beta.2`。装好以后它每天自己检查一次有没有新版本（可以关闭）；在你选择安装之前不会安装任何东西。用 `.deb`/`.rpm` 安装的只会得到新版本页面的链接。想退回旧版本，请按预发布版本发布说明里的“Going back”一节操作。

在 macOS 和 Windows 上，桌面应用不会把 `pagelamp` 加进 PATH。连接 AI 应用不需要它（「连接 AI 应用」里会显示完整路径）；要运行文中的 `pagelamp …` 命令，请用那个完整路径，例如 macOS 上的 `/Applications/PageLamp.app/Contents/MacOS/pagelamp doctor`。

**上手**：
1. 把课件放进一个文件夹，每门课一个子文件夹，里面可以按「Week 1」「Week 2」分周（支持 PDF、.pptx、.docx、Markdown、文本等；旧版 .ppt/.doc 和扫描版 PDF 只列出、不能搜索）；
2. （可选）在 Canvas 的 **Calendar → Calendar Feed** 复制日历订阅链接，用来导入截止日期；
3. 在桌面应用的引导页添加文件夹和日历订阅并同步；
4. 打开「连接 AI 应用」，按提示把 PageLamp 加到 Claude Desktop 等应用里（改 Claude Desktop 配置前要先**完全退出** Claude Desktop），重新打开后问：「用 PageLamp 看看我这周各门课在讲什么？」这一步是让你自己的 AI 应用通过 MCP 读取 PageLamp；PageLamp 本身不会运行这些应用。

**课程 AI 政策**：很多大学规定，除非任课老师允许，课程里不能使用生成式 AI——请先看 syllabus。在课程的「AI 使用规定」页记录每门课的政策（命令行：`pagelamp course policy`）；标为「禁止使用 AI」的课，PageLamp 不会把课件正文交给 AI（标题、截止日期和学习计划仍可用于规划）。任何课程都可以在同一页关掉「允许 AI 应用读取这门课的资料」。（alpha.3）PageLamp 自己用 AI 读取课程大纲时也遵守这两项设置；如果用的是云端模型，它还会就每门课分别问你：这门课的资料可不可以分享给 AI 服务？在你回答「可以」之前，什么都不会发送。这是另一个问题：一门课可以允许使用 AI，却不允许把课件上传给 AI 服务。不清楚时请问任课老师。（alpha.4）讲解一周的资料也遵守同样的规则。学习计划和每周笔记只用标题和日期，所以会包括所有未隐藏、正在进行的课程，标为「禁止使用 AI」的也在内。

**从课程大纲读取日期**（alpha.3）：在课程的「教学进度」页，PageLamp 会列出它从教学大纲、课程安排和公告里找到的开课日期、最后一天上课、假期、考试期和期末考试日期，每个日期都附上原文。在你接受之前什么都不会改变，所以请先和课程大纲核对。有几种办法：
- **不用 AI**：每次同步之后 PageLamp 会自己查找，你也可以点「不用 AI，直接查找日期」。查找在你的电脑上进行，免费，不发送任何内容；但它能认出的日期写法较少。
- **用 AI**：点「用 AI 读取课程大纲」；想一次读几门课，用「课程」页上的「用 AI 读取课程大纲」卡片。请先在「设置 → AI 模型」里设置一个模型。开始之前会显示预估费用，超出每月预算（默认 5 美元，可以改）之前会先问你；如果 PageLamp 没有这个模型的价格，这两点都做不到。AI 可能出错。会发送什么、发给谁，见 [PRIVACY.md](PRIVACY.md)。
- **用你自己的 AI 应用**（alpha.4）：让它读取这门课的日期。它把日期连同原文一起交给 PageLamp，PageLamp 只保留原文里确实写明的日期。
- **自己填写**：同一页的「课程日期」里可以填写假期、考试结束日期、期末考试日期，以及全年课程的第二部分。

**截止日期**（beta.1）：侧边栏的「截止日期」按天列出所有课程还没完成的截止日期，范围是接下来 30 天或 120 天，最上面是接下来 30 天里的考试。
- 做完一项就打勾，在「本周」和课程的「截止日期」页里也可以。Canvas 的待办列表显示已提交的，也算完成。在 PageLamp 里打勾不会改动 Canvas 里的任何内容。
- 下面有两个收起的列表：已经过期但没有打勾的，以及已完成的。
- 「保存为日历文件…」把未完成的截止日期、接下来的考试和学习计划的任务写成一个文件，可以导入你的日历应用。这个文件是一份副本，之后截止日期有变化，它不会跟着变。

**学习计划、讲解和每周笔记**（beta.1）：PageLamp 可以用你在「设置 → AI 模型」里设置的模型来写，每项功能可以选不同的模型。不用这些也没关系：你自己的 AI 应用照常读取你的课程。
- **学习计划**：在「课程」页「我的学习计划」旁边点「用 PageLamp 规划…」。先得到一份草稿，点了「使用这份计划」才会生效。完成一项任务就打勾。
- **讲解一周的资料**：在课程的「讲解」页。每个要点都注明出自哪一页；看起来像评分作业的资料会略过，除非你自己加上。
- **每周笔记**：在「课程」页点「写我的每周笔记」，它会用几句话说明接下来几天的安排和该把重点放在哪里。在「设置 → 每周笔记」里可以让它每周一自动写一次，需要你自己的 API 密钥或这台电脑上的模型。这项设置默认关闭。

开始之前会显示预估费用，超出每月预算之前会先问你；如果 PageLamp 没有这个模型的价格，这两点都做不到。写出来的内容都标明由 AI 生成。AI 可能出错。会发送什么、发给谁，见 [PRIVACY.md](PRIVACY.md)。

**提醒**（beta.2）：PageLamp 可以在截止日期前两天和前一天提醒你，每周总结一次你这一周，也可以告诉你学习计划里今天要做什么。默认全部关闭，第一次同步之后它会问你要不要开启，也可以在「设置 → 提醒」里开启。
- 只有 PageLamp 在运行时才会有提醒。所以开启之后，关闭窗口时它会留在托盘里（Mac 上是菜单栏），并在你登录时自动在那里启动。要完全退出，点托盘菜单里的「退出 PageLamp」。
- 提醒是系统通知，系统可能不显示：Mac 会问你一次是否允许 PageLamp 发送通知，勿扰模式也会让通知不出现。所以发出过的提醒也会列在 PageLamp 里的「自你上次打开 PageLamp 以来」，直到你点「知道了」。
- 在 Mac 上，请先把 PageLamp 移到「应用程序」文件夹；直接从磁盘映像打开的 PageLamp 无法自动启动。

**命令行**（alpha.4）：
- `pagelamp deadlines`：列出还没完成的截止日期（带编号）和这几天里的考试。`--done 2` 把第二项标为完成。
- `pagelamp export ics --out pagelamp.ics`：写出日历文件。
- `pagelamp remind`：显示到时间的提醒，没有就什么都不显示。`--digest` 显示你这一周的概况。这里显示过的提醒，应用不会再发一次通知。
- `pagelamp plan`、`pagelamp note`、`pagelamp explain <课程>`：写学习计划、每周笔记，讲解一周的资料。先为每项功能选一个模型，可以在应用里选，也可以用命令，例如 `pagelamp ai use study-plan <服务商> <模型>`；`pagelamp ai estimate --feature study-plan` 会显示运行一次最多花多少钱。

（beta.1）在 Mac 上，你添加的令牌、链接和密钥，应用和它自带的 `pagelamp` 都能读取。早期版本保存的，以及你单独安装的 `pagelamp`，macOS 仍可能要求输入登录钥匙串的密码。在应用里重新添加一次令牌、链接或密钥，应用和它自带的 `pagelamp` 就不会再问。（beta.2）PageLamp 不会自己弹出这个询问：自动同步会跳过这样的来源，并告诉你它在等你确认。

**遇到问题**：在「设置 → 帮助与反馈 → 复制诊断报告…」先查看再复制报告（课程名已替换为 Course 1、Course 2，令牌和日历链接已去除；运行过 `pagelamp sync -v` 之后，报告里还可能有文件名、页面名和 Canvas 课程编号，不想公开的请先删掉），贴到 [GitHub issue](https://github.com/Euswbnix/pagelamp/issues/new/choose)。不要贴令牌、日历订阅链接或课件。

**Canvas 访问令牌**：想直接从 Canvas 同步，需要在 Canvas 里生成一个个人访问令牌：
1. 在 Canvas 中打开 **Account → Settings**，往下找到 **Approved Integrations**，点 **+ New Access Token**；
2. 用途（Purpose）如实填写，例如“个人学习规划，只读”，并选好到期日期（Canvas 会显示允许的最长期限）；
3. 点 **Generate Token**，马上复制令牌——它只显示一次；
4. 在 PageLamp 里打开「数据来源与同步 → 添加数据来源 → Canvas 访问令牌」，填入你平时打开 Canvas 用的地址（例如 `https://canvas.school.edu`），粘贴令牌；命令行用 `pagelamp canvas add --base-url https://canvas.school.edu`。PageLamp 会先向 Canvas 验证令牌，再把它保存在系统钥匙串中。

如果看不到 **+ New Access Token**，说明你的学校关闭了学生访问令牌，请改用「课程文件夹 + 日历订阅」。令牌代表你本人访问 Canvas，不要交给别人；过期后生成一个新的，在这个来源上点「更换访问令牌」；想停止 PageLamp 的访问，在同一个 Canvas 页面删除这个令牌即可。


Canvas 可能会像记录其他访问一样记录同步：就我们所知，课程访问报告（老师能看到）里可能出现 PageLamp 读取的模块、页面、作业、文件和公告列表，以及它读取的每个页面；同步也可能刷新课程里显示的你的“上次活动”时间。Canvas 自己的记录我们看不到。下载文件可能会让模块要求算作“已查看”，所以默认不下载。

（v0.3）PageLamp 读一门课的这些部分：模块、列表里的页面和文件、课程首页显示的页面，以及这些文字、教学大纲和公告里链接到的同一门课的页面（只跟一层，有数量上限）。链接到的文件只登记；和其他文件一样，只有你要求下载时才会下载。Canvas 列表里带修改时间的页面，只在新增或有变化时读取（升级到 v0.3 后有一次例外：在没有显示“文件”列表的课程里，没有变化的页面会再读一次，用来找出它链接的文件）；没有修改时间可查的页面（课程没有显示“页面”列表时的首页、模块里的页面和链接到的页面），在你每次点“同步”或运行 `pagelamp sync` 时重新读取，自动同步最多一天读一次。课程没有显示的“页面”列表和“文件”列表，PageLamp 不会去请求。作业和测验仍然只保留标题、截止日期和链接。

（v0.3）模块要求你“查看”而你还没看过的页面，PageLamp 不读：就我们所知，替你读可能会让它算作已查看。有两种情况它事先无法知道：第一次读一门课的首页时，以及链接用的是这种页面的另一个地址时。如果它因此打开了这样的页面，同步结果里会说明，之后在你看过之前不会再读。v0.1.0 没有这条规则，会读取模块里的所有页面。

（v0.3）每门课里 PageLamp 没读到的部分会连同原因记录下来。`pagelamp sync` 会显示通过链接找到了什么、有多少项没能读取；带原因的清单会交给你的 AI 应用，并告诉它不要猜测这些内容。

（v0.3）PageLamp 应用运行期间也会自己同步，默认每天两次，可以改成每天一次或关闭。你不在应用前时，它先验证令牌，然后只向 Canvas 请求你的课程列表（含每门课的教学大纲）、截止日期和各门课的公告，不请求任何课程的模块、页面、文件列表或作业。上面说的完整同步在你发起同步时进行。上次完整同步已经够久（或有新发现的课程还没读过）、而你正在使用应用时，它也会自己进行：你打开 PageLamp，切回它并在窗口里点击或按键（滚动不算），更新后关闭“有哪些新变化”，或更改自动同步设置（「数据来源与同步 → 自动同步」）。窗口只是被切到前台不算。自动同步从不下载文件。

PageLamp 的 MCP 服务从不连接 Canvas 或互联网：它读取你电脑上的数据库。它只在两种情况下写入：你的 AI 应用请求保存内容时（学习计划，或（alpha.4）课程日历提议）；以及更新之后有一次，用来把数据转成新格式、（v0.3）清理已保存的链接地址。同步是单独的一步，用的是你自己的 Canvas 令牌：由你发起，或者（v0.3）由运行中的 PageLamp 应用按你的设置发起。MCP 服务不给你的 AI 应用任何发起同步的途径。（v0.3）它还会告诉 AI 应用不要替你同步；v0.1.0 没有这句提示，能执行命令的 AI 应用有可能自己运行 `pagelamp sync`。

**隐私**：数据只存在你的电脑上。只有两种情况下课程内容会发到 AI 服务：你向自己的 AI 应用提问时，它读取的内容会发到你自己的 AI 账号；（alpha.3）你让 PageLamp 用云端模型读取课程大纲时，（alpha.4）或用它讲解一周的资料、写学习计划或每周笔记时（后两项只发送标题和日期，不发送资料的正文；（beta.1）每周笔记也可以在周一自动写，但要你先打开这项设置）。后一种情况需要你自己的 AI 服务商 API 密钥，费用由服务商向你收取；也可以用这台电脑上的模型（Ollama 或 LM Studio），那是免费的。只有在你回答过这门课的资料可以分享之后，云端模型才会收到资料的正文。API 密钥保存在系统钥匙串中。v0.1.0 到 v0.3.0-alpha.2 没有任何功能会调用 AI 模型；在 v0.3.0-alpha.2 中，只有命令 `pagelamp ai test` 会向模型发送内容，即一个很小的测试请求，其中没有课程内容。PageLamp 从不转售或代付 AI 用量，也从不读取、保存或发送你登录 AI 账号所用的凭据（密码或令牌）。详见 [PRIVACY.md](PRIVACY.md)。

**路线图**：v0.1（2026 年 9 月发布）：AI 应用通过 MCP 读取你的课程，macOS 和 Windows 安装包已签名。v0.3.0-beta.2（预发布）：以系统通知形式出现的提醒；开启后 PageLamp 会留在托盘里（Mac 上是菜单栏），并在你登录时自动启动；系统的密码询问不再自己弹出。它做不到的事见它的[发布说明](https://github.com/Euswbnix/pagelamp/releases/tag/v0.3.0-beta.2)。v0.3.0-beta.1（预发布）：「截止日期」页，可以打勾，也可以保存为日历文件；在应用里用你自己设置的模型写学习计划、讲解和每周笔记。它做不到的事见它的[发布说明](https://github.com/Euswbnix/pagelamp/releases/tag/v0.3.0-beta.1)。v0.3.0-alpha.4（预发布）：在命令行里标记完成的截止日期、导出日历文件、显示提醒，以及用你自己设置的模型写学习计划、每周笔记和讲解；你自己的 AI 应用可以提议课程日期。它做不到的事见它的[发布说明](https://github.com/Euswbnix/pagelamp/releases/tag/v0.3.0-alpha.4)。v0.3.0-alpha.3（预发布）：从课程大纲读取课程日期，可以不用 AI，也可以用你自己设置的模型；「课程日期」里可以填写假期、考试结束日期和第二部分。它做不到的事见它的[发布说明](https://github.com/Euswbnix/pagelamp/releases/tag/v0.3.0-alpha.3)。v0.3.0-alpha.2（预发布）：移除已结束的课程（可撤销）；同一学期的课程按同样的周次计算（目前只支持一所学校）；AI 应用得到的时间都是你的本地时间；修复了会丢失文件和设置的问题。v0.3.0-alpha.1（预发布）：自动更新；自动同步；按真实上课日期推算周次；已结束的课程归入「往期课程」；读取 Canvas 课程的范围更大也更谨慎，并列出没有读取的部分；新的界面。接下来到 v0.3.0 正式版之前：修复测试者在预发布版本里发现的问题。通过 MCP 连接你自己的 AI 应用会继续可用。PageLamp 自己的 AI 功能使用你的 API 密钥或这台电脑上的模型，不使用 ChatGPT 套餐；想用 ChatGPT 套餐，可以把 Codex 或 ChatGPT 桌面版作为你的 AI 应用，通过 MCP 连接 PageLamp。这些功能也不提供 Claude 套餐；只有 Anthropic 书面确认允许才会提供。发布前计划可能调整，已完成的内容见 [CHANGELOG](CHANGELOG.md)。

**声明**：PageLamp 是独立的开源项目，与 OpenAI、Anthropic、Instructure（Canvas）以及任何大学都没有关联，也没有得到它们的认可或赞助。文中提到 Claude、ChatGPT、Codex、Canvas，只是为了说明 PageLamp 能配合哪些应用和服务使用；Claude 是 Anthropic 的商标，ChatGPT 和 Codex 是 OpenAI 的商标，Canvas 是 Instructure, Inc. 的商标。

## License

[Apache-2.0](LICENSE). PageLamp is an independent open-source project. It is not affiliated with,
endorsed by, or sponsored by OpenAI, Anthropic, Instructure or any university. Claude is a
trademark of Anthropic; ChatGPT and Codex are trademarks of OpenAI; Canvas is a trademark of
Instructure, Inc. They are named here only to say which apps and services PageLamp works with.
