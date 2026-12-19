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
| Course list, syllabuses, modules, material titles and text, announcements, deadlines and other dated items from your Canvas planner (your own planner notes and calendar events included: title, date and link), your study plan, your per-course settings (AI policy, AI access, term dates, hidden; **(v0.3)** that you are still taking a course PageLamp counts as past; **(next)** your answer about whether the course's materials may be shared with AI services, which course of the same session its dates were copied from, and which of its materials you added to or left out of the ones its syllabus is read from; for one you left out that is gone since, a fingerprint of its content (a hash), so that the same file under another name stays out) | a SQLite database in your data folder (macOS `~/Library/Application Support/dev.PageLamp.PageLamp`, Windows `%APPDATA%\PageLamp\PageLamp\data`, Linux `$XDG_DATA_HOME/pagelamp`, or `PAGELAMP_HOME`) | so your AI app can answer questions about your courses |
| Your sources: the Canvas address and the name Canvas shows for your account, a course folder's full path, when each source last synced and its last error | the same database (and, **(v0.3)**, its backup); PageLamp doesn't give the name or the path to your AI app | to show "Connected as …" and each source's state |
| Files you ask PageLamp to download from Canvas | the `files/` folder next to the database, one folder per course | so their text can be indexed |
| **(next)** Your earlier copy of a downloaded file, when the file was downloaded again and you changed the copy | the same folder, beside the new one; it goes to the system Trash with that folder, or is kept with it, when you remove the course or the source | so that you don't lose your changes; PageLamp doesn't read this copy |
| **(next)** For each file PageLamp downloaded: a checksum (SHA-256) of it as it came from Canvas, where it was saved, and its name and folder number in Canvas | the same database; deleted when you remove the source, or with a removed course's data | to see whether you changed the copy and which file a new upload replaces, so that a sync never replaces your changes |
| Canvas access token, calendar-feed link | your operating system's keychain (macOS Keychain, Windows Credential Manager, Linux Secret Service) — never in the database, logs or AI output | to sync on your behalf |
| **(v0.3)** Your update settings, the result of the last update check, and the version you last ran | the same database | to know when the next check is due and to show "What's new" once |
| **(v0.3)** Your automatic sync setting, and when PageLamp last synced or tried to | the same database | to know when the next sync is due |
| **(v0.3)** For each Canvas course, a list of what PageLamp didn't read and why: the title Canvas shows for the item (a tab, a module item, a page or a file), its link and a reason; and which pages and files the texts it read link to (addresses only, never a link's words) | the same database; deleted when you remove the source | to tell you and your AI app what isn't in PageLamp, and to avoid reading a page again just to follow its links |
| **(next)** For a course of your course folder that your AI app may not read, or whose folder is missing: a checksum (SHA-256) of each of its files, also of files it doesn't have any more | the same database; deleted when your AI app may read the course and a sync has read its folder, when you remove the source, or with the course | to know the text again if it turns up in another folder, so that text your AI app may not read stays closed |
| **(next)** For a course of your course folder that holds files of such a course: the folder name and ID of the course for whose files PageLamp turned AI access off here (only the ID, which has the folder's name in it, once you turned it on again); and checksums (SHA-256) of the files the two courses share and, once the other course's data is deleted, of those that came from it | the same database; deleted with the course that holds the files, or when you remove the source. The checksums also go when you turn the course's AI access on | to show you why AI access is off, to know that text again in other folders, and not to turn AI access off again for the same course after you turned it on |
| **(v0.3)** A backup of the database, made before an update changes its format | `pagelamp.db.v<N>.bak` next to the database (on macOS and Linux its permissions let only your account read it); only the newest is kept, and it is deleted when you remove your last source | so a failed update can be undone. It holds the same course data as the database |
| **(next)** For each course you removed: its name and code, its ID at its source (the Canvas course ID or the folder's name) and which source it came from, why and when you removed it, when its data is to be or was deleted, your choices for deleting it, whether its downloaded files still wait for the Trash, whether Canvas restricts access to it by date, and your settings for it (AI policy and its note, AI access (and for files of which courses PageLamp turned it off, or you turned it on again), your answer about sharing its materials with AI services, whether it was hidden, the dates you set (and that you confirmed them), that you are still taking it (and until when), its calendar's dates (and where they came from) without break labels or week topics, and which of its materials you added to or left out of the ones its syllabus is read from: their IDs at their source, for a course folder the file's path in it, and the fingerprints of left-out ones that were gone); no material text | the same database, until you undo the removal, a restore brings the course back, you choose *Forget* (or run `pagelamp course forget`), or you remove its source | so a sync doesn't add the course back, and restoring it brings your settings back |
| **(next)** The model providers you add (their kind, name and address, when you added them and the result of their last test), which model each of PageLamp's AI features would use and how hard it thinks, which language explanations are written in (the app's or the course materials'), your monthly AI budget, for each provider which version of PageLamp's note on its use of your data you accepted, and when (a server on this computer has a second note, for models it may run in the cloud), the models without a known price you accepted, which servers on this computer you added without a key, and for Ollama on this computer the models it last listed and whether each runs on this computer | the same database | to use the providers you set up the way you chose |
| **(next)** API keys for model providers | your operating system's keychain, like your Canvas token — never in the database, logs or AI output | to reach the provider on your behalf |
| **(next)** What PageLamp's AI features wrote for you, with its label (provider, model, date) and which materials were sent (their ids, never their text) | the same database; of each kind (explanations: for each course and week; syllabus readings: for each course; plans and weekly notes: in all), the latest 5 results, the latest 5 plan drafts, and the latest 5 runs that failed or were stopped (no answer, only which materials they used or left out); a plan you chose to use is also kept as a study plan (see *Plans, explanations and weekly notes* below); a syllabus reading stays with the calendar it proposed, and a calendar proposal you dismissed is kept for 30 days (it goes at the next calendar proposal, dismissal or sync after that) | so you can read it again and see where it came from |
| **(next)** Calendar proposals your AI app sends with the MCP tool `propose_course_calendar`: the dates it found with short labels, the topics of the weeks in a schedule, short quotes of the materials' own words (up to 300 characters each) and which materials they come from; and, for today, how many proposals your AI app sent for each course (at most 3 a day) | the same database; a proposal until you accept it (it becomes the course's calendar; once you replace or clear that calendar, it stays, with its quotes, for undo: PageLamp keeps the latest 3 earlier calendars of a course, whoever proposed them, and a fourth after you clear the dates, until the course's next calendar) or dismiss it, a newer one from your AI app replaces it, or the course's data is deleted (after you remove the course, or with its source); one you dismissed for 30 days (it goes at the next calendar proposal, dismissal or sync after that); today's counts until the first proposal on a later day. `pagelamp ai remove --all` keeps them: your AI app wrote them, not PageLamp's AI features | so you can check a proposal before accepting it, and to limit how many your AI app sends |
| **(next)** One line per AI run: when, provider, model, feature, tokens, estimated cost (with OpenRouter, what it says it charged if that is more) and how the run ended (for example stopped, cut off or declined by the model) | the same database, deleted once 13 months old (at the next AI run or sync) | to show your usage (`pagelamp ai usage`) and keep runs within your budget |
| **(next)** Your reminder settings (which reminders, on which day and at what time, and your answer to *Keep PageLamp in the tray and start it at login*) and the reminders already shown, with when each was shown (each by an id made of the reminder's kind and a deadline's id and due time, or of a date) | the same database; shown ids more than 60 days old are removed the next time a reminder is marked shown | so each reminder is shown once |
| **(next)** Whether to prepare your weekly note on Mondays, and the last Monday PageLamp tried to prepare it by itself | the same database | so PageLamp tries it by itself at most once a Monday |
| **(next)** A login item, if you turn on *Keep PageLamp in the tray and start it at login* | macOS `~/Library/LaunchAgents/dev.pagelamp.desktop.plist`; Windows the `PageLamp` value in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` (Windows may also keep a `PageLamp` value under `…\Explorer\StartupApproved\Run`); Linux `~/.config/autostart/PageLamp.desktop` | to start PageLamp in the background when you log in |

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
  your account settings with them — check them. **(next)** With it go your computer's date and time
  and its difference from UTC (not the name of your time zone), so that your AI app names the right
  day for a deadline.
- **(next) When you use PageLamp's own AI features** (reading a syllabus for the course's dates,
  `pagelamp course calendar <course> --read`; *Plan your study*, `pagelamp plan`; *Explain a
  week*, `pagelamp explain <course>`; and the *Weekly note*, `pagelamp note`; the app's screens for
  them are still turned off): PageLamp sends the model you chose only what that feature needs, and
  only after you have read what that model receives. Each runs only when you start it, except a
  weekly note PageLamp prepares by itself on Mondays, and only if you turned that on with a model
  you added yourself (see below). Plans and weekly notes send the structure of your courses, never
  material text. Syllabus readings and explanations send material text: to a model in the cloud
  only that of a course you answered `allowed` for (whether its materials may be shared with an AI
  service).
  - With an API key, it goes to that provider (for example OpenAI or Anthropic) under your API
    account and that provider's terms. What the provider keeps or uses for training depends on those
    terms and your settings with them.
  - With a model on this computer (for example Ollama or LM Studio), it stays on your computer —
    unless you set the model's address to another computer, which then receives it, or the model
    server (such as Ollama) runs that model in the cloud (`pagelamp ai models` marks it "cloud")
    and passes it on there. Such a model gets the material text of a course only once you have
    answered `allowed` for the course (see below; plans and weekly notes send its structure only).
    Before each reading, plan, explanation or weekly note, PageLamp asks Ollama for its list of
    models: a model it marks as in the cloud or doesn't list, or an answer that isn't a usable
    list, counts as in the cloud. If Ollama doesn't answer (not running, too slow), the run stops
    and nothing is sent.
    PageLamp trusts that the LM Studio preset's address is LM Studio on this computer, which runs
    its models here. Any other server on this computer (`custom`) can't tell PageLamp where it
    runs a model, so its models count as in the cloud.
  - A syllabus reading sends the text of the course materials it reads (the ones most likely to hold
    the dates and those you add, as far as they fit, and passages with dates from others), each with
    the material's title and, when known, where in it the text is (such as the page). With it go the
    course's name, today's date, its term and session with their dates, the names and unlock dates
    of its modules, the titles and posting dates of its week-numbered materials (also ones whose
    text it doesn't read), and the titles and dates of its class events (these can include a
    deadline that PageLamp doesn't recognize as an assignment, a quiz or an exam). No model gets the
    material text of a course whose AI access you turned off or whose AI policy is "No AI". A model
    in the cloud gets it only once you have answered `allowed` for the course with `pagelamp course
    sharing`: as long as you haven't answered, or answered `not-sure` or `not-allowed`, nothing of a
    syllabus reading is sent to it. Changing the answer from `allowed` stops a reading under way
    there: nothing more is sent, and no dates are kept from it (what was already sent can't be
    taken back). `pagelamp course calendar <course>` lists the materials a reading would send,
    before you answer, and sends nothing.
  - *Plan your study* (`pagelamp plan`) sends the structure of your courses, never material text:
    for each visible, active course (or each one you pick), its name, whether AI may read its
    materials (by its AI settings and by your answer, or that you gave none, about sharing them with
    AI services), its current week, where it is in its term (such as in classes or in a break), with
    the dates of the breaks, the last class and the end of exams in the days you plan and of a break
    that ended in the 7 days before, the titles and kinds of this and next week's materials (or of
    the last 14 days' materials when its weeks aren't known), those of up to 40 of its other
    materials (160 in a plan), by week and with how many there are, when it has a quiz or an exam in
    the days you plan or on the day after, or is in its exam period, and the titles, kinds, dates
    and times of its deadlines (assignments, quizzes and exams, pages and discussions with a to-do
    date, and entries of its calendar that may be work to hand in: those whose title looks like
    graded work, and those a calendar feed has at one time of a day without a length; not its other
    classes) in the days you plan and on the day after them, with PageLamp's ids for the course and
    those materials, which include your Canvas site's address or your folder and file names. The
    titles, kinds, dates and times of the deadlines in your calendar that no course is linked to are
    sent too, for the same days. PageLamp can't tell whether such an entry is for a course or your
    own, so it goes by the words: an entry whose title (or the text in brackets behind it) has a
    word such as quiz, test, exam, due or submit is sent, even if it is your own ("Eye exam"), and
    so is whatever Canvas's calendar feed says is an assignment. Your own notes in Canvas's planner
    (also those you put under a course), the entries of your own Canvas calendar, and entries
    without such a word aren't sent. An entry that names a course you hid or removed is left out,
    unless it names one you see as well; when it doesn't name its course, PageLamp can't tell that
    it belongs to one of those, and sends it like the others. Of a break only its kind is sent, not
    the name your course gives it. Courses whose AI access is off, whose AI policy is "No AI" or
    that you haven't answered `allowed` for are planned from this structure too, also with a model
    in the cloud; hidden and removed courses are left out. If you hide or remove one while a plan or
    a weekly note is being written, nothing is sent again and the result isn't kept. A plan's
    request also holds today's date, the days the plan covers, your study hours, your days off and
    what you type in *Anything to focus on?* (`--note`, up to 500 characters), which is not kept.
  - *Explain a week* (`pagelamp explain <course>`) sends the text of one week of a course's
    materials (or of its last 14 days' materials when the course's weeks aren't known), with the
    course's name, the week number and the materials' titles. It never runs for a hidden course or
    a course whose AI access you turned off or whose AI policy is "No AI", and with a model in the
    cloud only for a course you answered `allowed` for: until then nothing of it is sent, and
    changing the answer stops it like a reading: nothing more is sent, and no explanation is kept
    from it. An explanation that waits for your answer lists the materials it would send. It leaves
    out links to other sites, materials without readable text, materials whose
    titles look like graded work (assignments, quizzes, exams…) unless you include them
    (`--include`), and whatever goes over its length limit.
  - The *Weekly note* (`pagelamp note`) sends the same kind of structure, never material text,
    whatever each course's AI settings or sharing answer, for the days the note covers (today and
    the next 7 days) and with their dates: your visible, active courses (also with the number of the
    week that begins next Monday), the deadlines (not the classes) on those days of your other
    visible courses, the deadlines that no course is linked to (as for a plan), and your study
    plans' progress (how many of the last 7 days' items you ticked, in your plan and in those it
    replaced in these days, with the day they are counted from when all of these plans are newer
    than that, and today's items' titles and whether they're ticked).
    You start it with `pagelamp note`, or *Write my weekly note* (*Write a new note* once you have
    one) in the app. If you turn on *Prepare my weekly note when I open PageLamp on Monday* in the
    app (its screens are still turned off), which works only with a model you added yourself (an API
    key or a model on this computer), PageLamp also starts it itself on Mondays while it runs (at
    launch, or within the hour if it's already running), unless you already wrote one that day: one
    try a Monday whatever the result, and never when its estimated cost would take you over your
    monthly budget (a model without a known price isn't limited by the budget).
- **(next) Reminders** stay on your computer: PageLamp works them out from what it already has, with
  no model and no network request, and shows them as notifications only if you turned them on (see
  below; the app's screens for them are still turned off). `pagelamp remind` prints the reminders
  that are due, with no network request, and marks them shown. A reminder notification holds only
  a course code (or the course's name if it has no code) with a deadline's title and the day and
  time it is due, or a count of deadlines or of today's plan items — never the text of your
  materials. The one notification you get when you turn reminders on only says that they are on.
  The tray icon and the login item make no network requests of their own.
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
  models` asks for that list again, and so does `pagelamp ai use` unless you add `--no-check`;
  before a syllabus reading, a plan, an explanation or a weekly note with a model of Ollama on this
  computer, PageLamp asks Ollama for it too (on this computer).
  `pagelamp ai test` sends the model a tiny test request with no course data; PageLamp may send it
  again if the call fails, with a simpler answer format, or once to ask for a corrected answer. A
  provider on this computer (such as Ollama) is reached on this computer, unless you gave it the
  address of another one; if it runs the model in the cloud (`pagelamp ai models` marks it
  "cloud"), it passes the test request on to its cloud service. Course data goes to these providers
  only through PageLamp's own AI features (see above).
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
  course has a changed version in its place, a copy that an earlier sync already found stays
  readable too. PageLamp knows files by their content, so a file you changed in between isn't
  recognised. Nor are files in another course folder, or the files of a course you removed, once its
  data is deleted, except those in a course that PageLamp had closed for them. If you let your AI
  app read the first course, even for a while, PageLamp forgets the files that course doesn't have
  any more: **in the next folder such a file moves to, your AI app can read it.** And PageLamp
  doesn't look for such files in a course marked "No AI": what moved into it can be read once you
  change that.
- **(next) Sharing a course's materials with AI services:** `pagelamp course sharing <course>
  allowed|not-sure|not-allowed` (the app's screens for it are still turned off) records your
  answer, for example from the syllabus. Only with *allowed* do models in the cloud that PageLamp
  itself runs get that course's material text; with any other answer, or none, they don't. Models on
  this computer and your own AI app aren't affected. Without an answer, the command shows the one
  you gave and what each answer does.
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
- **(next) Reminder notifications, the tray icon and starting at login** (the app's screens for
  them are still turned off): off until you answer *Yes, remind me* in onboarding or turn on *Settings → Reminders → Keep PageLamp in the tray and start it
  at login*. Until then, reminders that came due show only inside PageLamp, under *Since you last
  opened PageLamp*. With it on, PageLamp shows a tray icon (on Linux only if an AppIndicator library
  is installed), closing its window keeps it running, and a login item (see the table above) starts
  it in the background, in the tray, when you log in. You can then turn reminders for deadlines,
  your week and today's study plan on or off one by one (the first two are on by default). Turning
  the switch off stops the notifications and removes the tray icon and the login item; from the next
  time you open PageLamp, reminders that are still due show only inside it, under *Since you last
  opened PageLamp*. Hidden and removed courses get no deadline reminders. Uninstalling PageLamp
  removes the login item on Windows. On macOS and Linux it stays behind: turn the switch off before
  you delete PageLamp, or delete that file yourself.
- **(next) Plans, explanations and weekly notes:** *Delete…* removes one explanation or weekly note
  (in the app; its screens are still turned off; `pagelamp explain <course> --saved` and `pagelamp
  note --saved` list them). Turn off *Settings → Weekly note → Prepare my weekly note when I open
  PageLamp on Monday* to stop the Monday note. A plan you chose to use (*Use this plan*, or
  `pagelamp plan --save` / `--accept <id>`) becomes your study plan, and earlier ones stay:
  PageLamp keeps the latest 50 study plans, its own and those your AI app saved. `pagelamp ai
  remove --all` keeps them all, PageLamp's with their AI label. Removing a course or a source
  doesn't delete the weekly notes or plan drafts that mention it or its courses; but a plan draft
  with a hidden or removed course of a source goes with that source.
- **Remove a source** (`pagelamp sources remove <id>` or *Sources & sync → Remove*) deletes what
  was synced from it — its courses with your AI-policy and term settings for them (course folder
  and Canvas), its deadlines and events (calendar feed) — plus its token or feed link in the
  keychain. Your own course folder and anything in Canvas or your LMS calendar are never changed.
  For Canvas, the download folders of its courses go too, with everything in them, also files you
  put there yourself. **v0.1.0 and v0.3.0-alpha.1 delete these folders for good;** copy what you
  want to keep somewhere else first. **(next)** PageLamp moves them to the system Trash (the Recycle
  Bin on Windows), and nothing in them is deleted for good. The app says before you confirm how many
  files that is, and afterwards where each folder is (so does the command). A folder the Trash
  refuses stays in the data folder's `files/`, under a name that ends in `(kept)`, as do files you
  chose to keep when you removed a course: PageLamp never changes or deletes such a folder again,
  also if you add the same source later. If a folder can't be renamed either (for example because a
  file in it is open), it stays under its own name, and PageLamp uses it again if you add the source
  again. A folder that you replaced with a link stays as it is (if you add the source again, its
  downloads go through the link again), and so does one that a course of another source uses, until
  no course uses it (one you removed does until its data is deleted). If `files/` itself can't be
  read, because it is on a disk that isn't connected, nothing in it changes, and PageLamp names only
  that folder. If Windows asks whether to delete a folder for good because the Recycle Bin can't
  hold it, answer *No*: PageLamp then keeps it, as above. If the token or feed link can't be deleted
  from the keychain, the app and the command say so.
- **(next) Remove a course** (*Remove from PageLamp…* on the course's *Settings* tab, *Review past
  courses…* next to *Past courses* for several at once, or `pagelamp course remove <course>`) takes
  it out of every list and your AI app at once and stops syncing it. Unless you tick *Delete now
  instead of in 7 days* (`--now`), nothing is deleted for 7 days, and *Undo* in *Settings → Removed
  courses* (or `pagelamp course restore <id>`; `pagelamp course removed` lists removed courses and
  their ids) puts it back. After that, PageLamp can delete the course's data at any time, at the
  latest when it next starts or syncs (or at once with *Delete now* in *Removed courses*, or
  `pagelamp course purge <id>`): its modules,
  materials and announcements with their text and search index, the deadlines synced with it, its
  calendar, and what PageLamp's AI features wrote for that course alone (such as explanations
  and calendar proposals). Calendar-feed events linked to it aren't deleted: they lose that link, and
  those that name the course's code, also with an ending like H1 or Y5 after it (PHYS100H1 for
  PHYS100), are hidden while PageLamp remembers the removal. Your
  study plan keeps its items for the course, hidden for as long. For Canvas courses,
  the course's download folder goes to the system Trash (the Recycle Bin on Windows) with everything
  in it, also files you put there yourself, unless you tick *Keep downloaded files*
  (`--keep-files`): then it stays in the data folder's `files/`, under a name that ends in `(kept)`.
  Before you confirm, the app says how many files are in the folder and where they go (so does
  `pagelamp course remove --dry-run`), and names a folder in which it couldn't read everything.
  PageLamp never changes or deletes a `(kept)` folder again,
  not even when you restore the course or remove its source; delete it yourself when you no longer
  need it.
  If the course's folder can't be renamed (for example because a file in it is open), or the data
  folder's `files/` can't be read (for example because it is on a disk that isn't connected), the
  course's data isn't deleted yet, and PageLamp tries again at each start and each sync. If you don't tick it and the move
  to the Trash fails, the files stay where they are and PageLamp tries again at each start and each sync; before
  the course can come back, it tries the Trash once more and otherwise keeps the files in a folder
  whose name ends in `(kept)`. Files you put back from the Trash yourself are kept the same way. If
  Windows asks whether to delete the folder for good because the Recycle Bin can't hold it, answer
  *No*: the files stay, and Windows can ask again at the next start or sync.
  Files stay where they are if you replaced the course's folder with a link, or as long as a course
  of another source uses the same folder. PageLamp deletes the folder for good, with everything in it,
  only if you choose *Delete files permanently* after a move to the Trash failed (or `pagelamp
  course purge --permanent`). If you remove the course's Canvas source first, the folder goes to
  the Trash or gets a `(kept)` name, as above. Your own course folder and
  anything in Canvas are never changed. PageLamp ignores the folder of a course you removed from
  your own course folder; if you rename it, the next sync adds it as a new course. *Also delete the pre-update backup* (`--delete-backup`)
  deletes that backup for good when the course's data is deleted (an undo keeps it; if deleting it
  fails, PageLamp tries again at each start and each sync); without it the backup is kept. The backup is a copy
  of your whole database from before the last update, so it
  holds every course you had then, not just this one; the box is ticked by default (and `pagelamp
  course remove --dry-run` suggests `--delete-backup`) once the backup is 14 days old. A small
  record of the course stays (see the table above) until you choose *Forget* (`pagelamp course
  forget <id>`), a restore brings the course back, or you remove its source. *Forget* deletes your
  settings for the course too: if its source still lists it, the next sync adds it back with default
  settings, and your AI app can read it. *Restore* (`pagelamp course restore
  <id>`) also tries to bring back a course whose data was deleted, by syncing it again, and puts
  your saved settings back; it can't if Canvas no longer lists the course or restricts access to it,
  or while Canvas can't be reached. Its files come back as not downloaded, and announcements older than a
  year don't come back.
- **(next) Model providers** (the app's screens for them are still turned off): `pagelamp ai use`
  chooses the model each feature uses, and `pagelamp ai budget` sets a monthly budget. `pagelamp ai
  remove <provider>` deletes a provider, its API key in the keychain, the model choices that use it,
  the notes and unpriced models you accepted for it, and its model list. `pagelamp ai remove --all`
  deletes every provider, every API key, every AI setting, the usage history, what PageLamp's AI
  features wrote (calendar proposals included, waiting or dismissed, and earlier calendars they
  read, kept for undo), and the pre-update backup of the database (which may hold them). A course
  calendar you accepted from a syllabus reading stays, with its label saying which model read it; so
  do your courses, your answers about sharing, and the calendar proposals your AI app sent with
  `propose_course_calendar`, which your AI app wrote, not PageLamp's AI features (the table above
  says how long they are kept). A key is deleted before anything else: if the keychain doesn't let
  PageLamp delete it, `ai remove <provider>` changes nothing and says so, and `--all` removes the
  rest but keeps that provider and its key, and ends with an error that names them, so you can run
  it again (as it does for a provider added while it runs).
- **Delete everything:** remove each source first (so its token or feed link is deleted from the
  keychain) and, **(next)** if you added model providers, run `pagelamp ai remove --all` (so their
  API keys are deleted from it), then quit PageLamp and delete the data folder above. **(next)**
  Also empty the system Trash (the Recycle Bin on Windows): that is where the download folders of a
  source or a course you removed go, and replaced copies of downloaded files. Uninstalling the app
  doesn't do this. The database, downloaded files (**(next)** also those you kept from removed
  courses), **(v0.3)** the backup, the logs and the list of course names stay until you delete the
  folder. Your Canvas token or feed link isn't in
  that folder: it stays in your system's keychain, under the service name `dev.pagelamp`, until you
  remove the source in PageLamp or delete the entry there yourself. **(next)** So do your providers'
  API keys (entries named `llm:` and the provider's id), until you remove the provider with
  `pagelamp ai remove` or delete the entry yourself; removing a source doesn't delete them. The
  desktop app also keeps its display preferences (such as theme, language, transparency and
  contrast, which lists are open, and that the first-run setup is done) in its own app storage under
  `dev.pagelamp.desktop`; they contain no course data.

## AI disclosure

PageLamp does not generate content itself in v0.1.0 or v0.3.0-alpha.1. **(next)** It can also
write with a model you choose (for example, reading a syllabus for the course's dates): what it
writes is labelled AI-generated, with the provider, the model and the date, and a syllabus reading
is a proposal you check before accepting it. Text your AI app produces is AI-generated by that
app. PageLamp tells your AI app to cite course sources, tutor rather than produce graded work,
and respect each course's AI policy — but you are responsible for following your course and
university rules.

**(next)** Study plans, explanations and weekly notes carry the same label, and PageLamp drops
plan tasks (or only their description) and parts of weekly notes whose wording looks like doing
graded work (such as "Write A2's answers").

## Logs and diagnostic reports

PageLamp writes log files only on your computer, in the `logs/` folder of your data folder, and
keeps 7 days of them: each time it starts, it deletes the older ones. A short record of the last
crash (`logs/last-crash.json`: time, version, a redacted message and the place in the code) stays
until you dismiss the crash notice in the app or a later crash replaces it. Logs record what
PageLamp did (e.g. "synced 5 courses", request paths and status codes; from v0.3, for each sync
it starts by itself, whether you were at the app and the kind of thing that showed it, such as
"a key", never which one) — never tokens, API keys,
calendar-feed links, signed download links, course text or what was sent to a model; your home
folder is shown as `~`. A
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
files to go to the Trash. **(next)** It also gives the Codex version PageLamp pins and any it
installed, says the Claude plan isn't in this build, and counts PageLamp's AI runs of the last 13
months by outcome and the failed runs it keeps by kind (never model names, prompts or answers). Nothing is ever sent automatically — you decide whether to share a report,
e.g. in a GitHub issue.

To replace names of courses you have since renamed or removed, PageLamp keeps a small list of
course names, codes and folder names in `course-aliases.json` in your data folder (on macOS and
Linux its permissions let only your account read it; it is never included in a report). Each entry
is deleted 30 days after the course was last seen.

## Questions

Open an issue at https://github.com/Euswbnix/pagelamp/issues (don't include personal data), or see
[SECURITY.md](SECURITY.md) for security reports.
