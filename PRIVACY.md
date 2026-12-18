# Privacy

*Last updated: 2026-12-18 · applies to PageLamp v0.1.0 (the latest stable release), v0.3.0-alpha.1
(a pre-release) and the main branch. Items marked **(v0.3)** are true from v0.3.0-alpha.1 on;
v0.1.0 doesn't have them. Items marked **(next)** are on the main branch for the next pre-release
and in no release yet.*

PageLamp is a local app. There is no PageLamp server, account, analytics or telemetry. The people
who build PageLamp never receive your data.

## What PageLamp stores, and where

| Data | Where | Why |
|---|---|---|
| Course list, syllabuses, modules, material titles and text, announcements, deadlines and other dated items from your Canvas planner (your own planner notes and calendar events included: title, date and link), your study plan, your per-course settings (AI policy, AI access, term dates, hidden; **(v0.3)** that you are still taking a course PageLamp counts as past; **(next)** your answer about whether the course's materials may be shared with AI services, and which course of the same session its dates were copied from) | a SQLite database in your data folder (macOS `~/Library/Application Support/dev.PageLamp.PageLamp`, Windows `%APPDATA%\PageLamp\PageLamp\data`, Linux `$XDG_DATA_HOME/pagelamp`, or `PAGELAMP_HOME`) | so your AI app can answer questions about your courses |
| Your sources: the Canvas address and the name Canvas shows for your account, a course folder's full path, when each source last synced and its last error | the same database (and, **(v0.3)**, its backup); PageLamp doesn't give the name or the path to your AI app | to show "Connected as …" and each source's state |
| Files you ask PageLamp to download from Canvas | the `files/` folder next to the database, one folder per course | so their text can be indexed |
| **(next)** Your earlier copy of a downloaded file, when the file was downloaded again and you changed the copy | the same folder, beside the new one; it goes with that folder when you remove the course or the source | so that you don't lose your changes; PageLamp doesn't read this copy |
| **(next)** For each file PageLamp downloaded: a checksum (SHA-256) of it as it came from Canvas, where it was saved, and its name and folder number in Canvas | the same database; deleted when you remove the source, or with a removed course's data | to see whether you changed the copy and which file a new upload replaces, so that a sync never replaces your changes |
| Canvas access token, calendar-feed link | your operating system's keychain (macOS Keychain, Windows Credential Manager, Linux Secret Service) — never in the database, logs or AI output | to sync on your behalf |
| **(v0.3)** Your update settings, the result of the last update check, and the version you last ran | the same database | to know when the next check is due and to show "What's new" once |
| **(v0.3)** Your automatic sync setting, and when PageLamp last synced or tried to | the same database | to know when the next sync is due |
| **(v0.3)** For each Canvas course, a list of what PageLamp didn't read and why: the title Canvas shows for the item (a tab, a module item, a page or a file), its link and a reason; and which pages and files the texts it read link to (addresses only, never a link's words) | the same database; deleted when you remove the source | to tell you and your AI app what isn't in PageLamp, and to avoid reading a page again just to follow its links |
| **(next)** For a course of your course folder that your AI app may not read, or whose folder is missing: a checksum (SHA-256) of each of its files, also of files it doesn't have any more | the same database; deleted when your AI app may read the course and a sync has read its folder, when you remove the source, or with the course | to know the text again if it turns up in another folder, so that text your AI app may not read stays closed |
| **(next)** For a course of your course folder that holds files of such a course: the folder name and ID of the course for whose files PageLamp turned AI access off here (only the ID, which has the folder's name in it, once you turned it on again); and checksums (SHA-256) of the files the two courses share and, once the other course's data is deleted, of those that came from it | the same database; deleted with the course that holds the files, or when you remove the source. The checksums also go when you turn the course's AI access on | to show you why AI access is off, to know that text again in other folders, and not to turn AI access off again for the same course after you turned it on |
| **(v0.3)** A backup of the database, made before an update changes its format | `pagelamp.db.v<N>.bak` next to the database (on macOS and Linux its permissions let only your account read it); only the newest is kept, and it is deleted when you remove your last source | so a failed update can be undone. It holds the same course data as the database |
| **(next)** For each course you removed: its name and code, its ID at its source (the Canvas course ID or the folder's name) and which source it came from, why and when you removed it, when its data is to be or was deleted, your choices for deleting it, whether its downloaded files still wait for the Trash, whether Canvas restricts access to it by date, and your settings for it (AI policy and its note, AI access (and for files of which courses PageLamp turned it off, or you turned it on again), your answer about sharing its materials with AI services, whether it was hidden, the dates you set (and that you confirmed them), that you are still taking it (and until when), and its calendar's dates (and where they came from) without break labels or week topics); no material text | the same database, until you undo the removal, a restore brings the course back, you run `pagelamp course forget`, or you remove its source | so a sync doesn't add the course back, and restoring it brings your settings back |
| **(next)** The model providers you add (their kind, name and address, when you added them and the result of their last test), which model each of PageLamp's AI features would use and how hard it thinks, your monthly AI budget, for each provider which version of PageLamp's note on its use of your data you accepted, and when, and the models without a known price you accepted | the same database | to use the providers you set up the way you chose |
| **(next)** API keys for model providers | your operating system's keychain, like your Canvas token — never in the database, logs or AI output | to reach the provider on your behalf |

PageLamp does **not** store assignment instructions or submissions — only assignment titles, due
dates and links; **(v0.3)** an assignment or a quiz can also appear, by title and link, in the
list of what wasn't read. Canvas sends each assignment's description along with the list of
assignments; PageLamp drops it and never stores it, and it never opens an assignment or a quiz. It
never reads your university password.

**(v0.3)** A link address in a Canvas page, announcement or syllabus can carry a parameter
(`verifier`, `sf_verifier`, `access_token`) that, as far as we can tell, opens a file for whoever
has the address. v0.1.0 stores such addresses as they are, and your AI app can read them with the
text. From v0.3 PageLamp removes these parameters from the link addresses in the text it stores,
and again from everything it gives your AI app. Two limits: a parameter whose name is written in
an encoded form can be missed, and a material's own link (for example a link your instructor put
in a module) is stored as it is and cleaned only on its way to your AI app. Text stored earlier
(materials, syllabuses, saved study plans) is cleaned once after the update: the app and the
`pagelamp` commands other than the MCP server don't open your data until that is done; the MCP
server starts in any case and cleans what it gives out. PageLamp also tries to clean it before it
makes the backup copy; if that try fails, the copy is still made and keeps the old addresses.

## What leaves your computer

- **Sync:** PageLamp connects to your LMS (read-only requests with your own token) and/or
  downloads your calendar feed. Course folders are read locally. A sync runs when you press Sync
  (or run `pagelamp sync`). **(v0.3)** What a sync reads of a Canvas course, and what Canvas may
  record of it, is in the [README](README.md#canvas-access-tokens).
- **(v0.3) Automatic sync:** while the PageLamp app is running, it also syncs by itself, twice a
  day unless you choose once a day or off (see below). A sync that fails is tried again later. It
  never downloads files. Course folders and calendar feeds are read in full by every automatic
  sync.
  - When nobody is at the app, PageLamp checks your token and asks Canvas only for your course
    list (with each course's syllabus), your deadlines and your courses' announcements. It makes
    no request for a course's modules, pages, file list or assignments. Canvas keeps its own
    records, and we can't promise that these requests leave none.
  - When you open PageLamp, come back to its window and click or type (scrolling doesn't count), close "What's new",
    or change this setting, and the last full sync is old enough or a newly found course hasn't
    been read yet, it runs the same sync as the Sync button. A window that only comes to the front
    doesn't count. Canvas may record a full sync as your activity in each course, as it would if
    you pressed Sync yourself.
  - PageLamp's MCP server gives your AI app no way to start a sync and tells it not to run one
    for you. PageLamp doesn't sync by itself while its app is closed.
- **When you ask your AI app a question:** your AI app (Claude, ChatGPT, Codex, …) reads the course
  information it needs from PageLamp on your computer and sends it to that AI provider **under your
  own account and that provider's terms**. What the provider stores or uses for training depends on
  your account settings with them — check them.
- **(v0.3) Update check:** once a day PageLamp downloads a small file from GitHub to see whether
  there's a new version. GitHub sees your IP address and your PageLamp version, as with any
  download; nothing about your courses is sent. The request carries only `User-Agent:
  PageLamp/<version>` and standard `Accept` headers: no cookies, and nothing about you or your
  computer in the address. PageLamp always asks before installing an update, which it then
  downloads from GitHub too. On Linux `.deb`/`.rpm` installs it only shows a download link. You can
  turn the daily check off (see below).
- **Downloading course files:** when you ask for a course's files, Canvas may send the download
  on to its file storage host; PageLamp follows it and doesn't send your token there.
- **Adding a source:** when you add a Canvas source or replace its token, PageLamp checks the
  token with Canvas right away; when you add a calendar feed or replace its link, it downloads the
  feed once.
- **A calendar feed that redirects:** PageLamp follows the redirect, to https addresses only, and
  so contacts the server the feed names.
- **Installing on Windows:** if your computer doesn't have Microsoft's WebView2 runtime (Windows
  11 comes with it), the installer is set to download it from Microsoft.
- **(next) Model providers:** when you add a model provider (`pagelamp ai add`) or replace its
  key, PageLamp asks the address given for it for its list of models, with its API key if it has
  one, before it saves anything. (The app has no screens for model providers yet.) `pagelamp ai
  models` asks for that list again, and so does `pagelamp ai use` unless you add `--no-check`.
  `pagelamp ai test` sends the model a tiny test request with no course data; PageLamp may send it
  again if the call fails, with a simpler answer format, or once to ask for a corrected answer. A
  provider on this computer (such as Ollama) is reached on this computer, unless you gave it the
  address of another one; if it runs the model in the cloud (`pagelamp ai models` marks it
  "cloud"), it passes the test request on to its cloud service. No PageLamp feature sends your
  course data to these providers yet.
- Nothing else. The PageLamp app, the `pagelamp` command and the MCP server contact no other
  server.

## Your controls

- **Per course:** turn off *"Let my AI app read this course's materials"*, or mark the course's AI
  policy as "No AI" — PageLamp then shares no material text for that course (deadlines, structure
  and your study plan remain available for planning). CLI: `pagelamp course ai-access <course> off`.
- **Hide a course** to keep it out of your AI app entirely: `pagelamp course hide <course>`.
  **(next)** Its dates can still set the weeks of the other courses of its school session, and you
  can copy them to those courses; your AI app is never told which course they come from (dates it
  lends are described as another course's of the same session, and copied dates as your own).
- **If you rename, move or lose sight of a course's folder:** **v0.1.0 and v0.3.0-alpha.1 forget
  these settings.** When a sync doesn't find the folder under its name, they delete the course with
  everything you set for it, and your AI app can read it again when the folder is back or has its
  new name. With those versions, check both settings after you change something in your course
  folder. **(next)** PageLamp keeps the course with your settings as "Folder not found", without
  its materials, until its folder is back or you remove it, and a folder that clearly is the same
  course under a new name keeps them. If files of a course your AI app may not read (also one you
  removed, until its data is deleted) turn up in another folder of the same course folder, PageLamp
  turns AI access off for the course they are in now, before any of their text can be read. The sync
  says so, and the course's AI access setting says why for as long as it is off for this reason. You
  can turn it on: then it stays on, also when more files of the same course follow. For a new
  folder, or one with a new name, a copy of one file is enough. For a course you already had, the
  file must be gone from the first course: **a copy that both have stays readable in the second**,
  because it can be a handout of both, until the first one doesn't have it any more. If the first
  course has a changed version in its place, the copy stays readable too. PageLamp knows files by
  their content, so a file you changed in between isn't recognised. Nor are files in another course
  folder, or the files of a course you removed, once its data is deleted, except those in a course
  that PageLamp had closed for them.
- **(next) Sharing a course's materials with AI services:** `pagelamp course sharing <course>
  allowed|not-sure|not-allowed` (the app's screens for it are still turned off) records your
  answer, for example from the syllabus. With
  *not-allowed*, models in the cloud that PageLamp itself runs never get that course's material
  text; your own AI app isn't affected.
- **(v0.3) Automatic sync:** *Sources & sync → Automatic sync* (Off, Once a day, Twice a day).
  With it off, PageLamp syncs only when you press Sync. CLI: `pagelamp sync --auto off`.
- **(v0.3) Update checks:** *Settings → Updates → Check for updates automatically*. With it off,
  PageLamp never checks on its own; *Check now* still works.
- **Files in the download folder:** you can open the `files/` folder, write in a downloaded file or
  put files of your own there. **v0.1.0 and v0.3.0-alpha.1 delete such files for good:** a full
  sync deletes every file directly in a course's folder there that it doesn't know (your own
  files, a copy you saved under another name, and the copy of a file that Canvas no longer lists),
  and a new version of a file replaces the copy you wrote in. With those versions, keep your own
  files and your annotated copies somewhere else. **(next)** A sync deletes none of them.
  - When you download files again and one has a new version, the copy PageLamp downloaded before
    goes to the system Trash if it is unchanged. If you changed it, it stays beside the new one, if
    need be as "… (my copy)", and the sync says so. PageLamp also keeps a copy when it can't tell.
    It can't for files an earlier version downloaded; if the instructor replaced such a file by a
    new upload, both copies stay and the sync doesn't mention it. The same goes for any replaced
    file while the course's Files list is hidden or can't be read.
  - The copy of a file that Canvas no longer lists for you stays on your computer, and PageLamp
    stops using its text. The text it already has stays in use while Canvas still names the file (a
    locked one, for example), if PageLamp knew it only from a link, and if the course's Files list
    is hidden or couldn't be read: PageLamp then can't tell that the file is gone.
  - PageLamp reads a downloaded file once for each version. When it is downloaded again later,
    PageLamp reads the fresh copy, not the one you changed. If you write in a file before it was
    read (because the sync was stopped, or the text couldn't be read and is tried again), what you
    wrote counts as the course's text, which your AI app can read.
- **Remove a source** (`pagelamp sources remove <id>` or *Sources & sync → Remove*) deletes what
  was synced from it — its courses with your AI-policy and term settings for them (course folder
  and Canvas), its deadlines and events (calendar feed), and for Canvas the download folders of its
  courses with everything in them — plus its token or feed link in the keychain. Those folders are
  deleted for good, not moved to the Trash: the course files you downloaded, your changed copies
  and any files of your own there. Copy what you want to keep somewhere else first. Your own course
  folder and anything in Canvas or your LMS calendar are never changed.
- **(next) Remove a course** (`pagelamp course remove <course>`; the app's screens for it are
  still turned off) takes it out of every list and your AI app at once and stops syncing it.
  Unless you add `--now`, nothing is deleted for 7 days, and `pagelamp course restore <id>` puts it
  back (`pagelamp course removed` lists removed courses and their ids). After that, at the next
  sync (or with `pagelamp course purge`), PageLamp deletes the course's data: its modules,
  materials and announcements with their text and search index, the deadlines synced with it, its
  calendar, and what PageLamp's AI features wrote for that course alone (such as explanations and
  calendar proposals). Calendar-feed events linked to it only lose that link, and your study plan
  keeps its items for the course, hidden while PageLamp remembers the removal. For Canvas courses,
  the files you downloaded go to the system Trash (the Recycle Bin on Windows) unless you add
  `--keep-files`; if that fails, they stay where they are and PageLamp tries again at each sync.
  PageLamp deletes them for good only if you run `pagelamp course purge --permanent` after a move
  to the Trash failed, or if you remove the course's Canvas source before its data is deleted,
  since removing a source deletes its courses' download folders with everything in them. Your own
  course folder and anything in Canvas are never changed. `--delete-backup` also deletes the
  pre-update backup for good when the course's data is deleted (an undo keeps it); without it the
  backup is kept. The backup is a
  copy of your whole database from before the last update, so it holds every course you had then,
  not just this one; `pagelamp course remove --dry-run` suggests `--delete-backup` once the backup
  is 14 days old. A small record of the course stays (see the table above) until you run
  `pagelamp course forget <id>`, a restore brings the course back, or you remove its source; after
  `pagelamp course forget`, the next sync adds the course back if its source still lists it.
  `pagelamp course restore <id>` also tries to bring back a course whose data was deleted, by
  syncing it again, and puts your saved settings back; it can't if Canvas no longer lists the
  course or restricts access to it, or while you're offline. Its files come back as not
  downloaded, and announcements older than 120 days don't come back.
- **(next) Model providers:** `pagelamp ai remove <provider>` (the app's screens for it are still
  turned off) deletes a provider, its API key in the keychain and the model choices that use it.
  `pagelamp ai remove --all` deletes every provider, every API key and every AI setting, and the
  pre-update backup of the database (which may hold them); your courses and your answers about
  sharing stay.
- **Delete everything:** remove each source first (so its token or feed link is deleted from the
  keychain) and, **(next)** if you added model providers, run `pagelamp ai remove --all` (so their
  API keys are deleted from it), then quit PageLamp and delete the data folder above. Uninstalling
  the app doesn't do this. The database, downloaded files, **(v0.3)** the backup, the logs and the
  list of course names stay until you delete the folder. Your Canvas token or feed link isn't in
  that folder: it stays in your system's keychain, under the service name `dev.pagelamp`, until you
  remove the source in PageLamp or delete the entry there yourself. **(next)** So do your providers'
  API keys (entries named `llm:` and the provider's id), until you remove the provider with
  `pagelamp ai remove` or delete the entry yourself; removing a source doesn't delete them. The
  desktop app also keeps its display preferences (such as theme, language, transparency and
  contrast, which lists are open, and that the first-run setup is done) in its own app storage under
  `dev.pagelamp.desktop`; they contain no course data.

## AI disclosure

PageLamp does not generate content itself (v0.1.0, v0.3.0-alpha.1 and the main branch). Text your
AI app produces is AI-generated by that app. PageLamp tells your AI app to cite course sources, tutor rather than produce graded work,
and respect each course's AI policy — but you are responsible for following your course and
university rules.

## Logs and diagnostic reports

PageLamp writes log files only on your computer, in the `logs/` folder of your data folder, and
keeps 7 days of them: each time it starts, it deletes the older ones. A short record of the last
crash (`logs/last-crash.json`: time, version, a redacted message and the place in the code) stays
until you dismiss the crash notice in the app or a later crash replaces it. Logs record what
PageLamp did (e.g. "synced 5 courses", request paths and status codes; from v0.3, for each sync
it starts by itself, whether you were at the app and the kind of thing that showed it, such as
"a key", never which one) — never tokens,
calendar-feed links, signed download links or course text; your home folder is shown as `~`. A
diagnostic report (*Copy diagnostic report* in the app, or `pagelamp report`) is created only when
you ask for it, shows you its full content first, and replaces course names with "Course 1",
"Course 2". It contains PageLamp's version, your operating system and processor type, where your
data folder is (your home folder shown as `~`), the database's format version and whether the
database and the keychain can be used, how many courses (and hidden courses), materials and
events you have, whether Claude Desktop, Claude Code and Codex have PageLamp in their settings
(yes or no; nothing else is taken from their files), each source's kind, whether its last sync
worked, when it last synced and its last error code (never its address, name or ID), the last
crash and the last 200 log lines. From v0.3 it also lists the result of the last update check
and of the last database update and backup, as codes only, whether the file reader can run, and
how many files couldn't be read, by reason. **(next)** It also lists the kinds of model provider you
added (never their names, addresses or keys), whether each one's key is in the keychain if it needs
one, whether model servers on this computer answer, how many courses' Canvas terms PageLamp rejected
as longer than a teaching term, and how many removed courses still wait to be deleted or for their
files to go to the Trash. Nothing is ever sent automatically — you decide whether to share a report,
e.g. in a GitHub issue.

To replace names of courses you have since renamed or removed, PageLamp keeps a small list of
course names, codes and folder names in `course-aliases.json` in your data folder (on macOS and
Linux its permissions let only your account read it; it is never included in a report). Each entry
is deleted 30 days after the course was last seen.

## Questions

Open an issue at https://github.com/Euswbnix/pagelamp/issues (don't include personal data), or see
[SECURITY.md](SECURITY.md) for security reports.
