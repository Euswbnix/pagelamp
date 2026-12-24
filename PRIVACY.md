# Privacy

*Last updated: 2026-12-24 · applies to PageLamp v0.1.0 (the latest stable release) and the
pre-releases v0.3.0-alpha.1 to v0.3.0-beta.2. Items marked **(v0.3)** are true from v0.3.0-alpha.1
on, and items marked **(alpha.2)**, **(alpha.3)**, **(alpha.4)**, **(beta.1)** or **(beta.2)** from
that pre-release on; the versions before don't have them.*

PageLamp is a local app. There is no PageLamp server, account, analytics or telemetry. The people
who build PageLamp never receive your data.

## What PageLamp stores, and where

| Data | Where | Why |
|---|---|---|
| Course list, syllabuses, modules, material titles and text, announcements, deadlines and other dated items from your Canvas planner (your own planner notes and calendar events included: title, date and link), every dated entry of a calendar feed you add, also one that belongs to no course (title, times and link, not its description), the study plans your AI app saved (the newest 50; PageLamp shows the latest), your per-course settings (AI policy and the note you type with it, AI access, term dates, hidden; **(v0.3)** that you are still taking a course PageLamp counts as past; **(alpha.2)** your answer about whether the course's materials may be shared with AI services, and which course of the same session its dates were copied from; **(alpha.3)** which of its materials you added to or left out of the ones its dates are read from, and, for one you left out that is gone since, a fingerprint of its content (a hash), so that the same file under another name stays out); **(alpha.4)** the deadlines you marked done or not done, with when, and whether Canvas's planner says you handed one in, were excused from it or marked it done there (not grades, nor a teacher's comments); a mark goes with its source; with its course, unless it is a calendar feed's deadline that is still in the feed (it then stays with that deadline); and, once its deadline is gone, two years after you set it | a SQLite database in your data folder (macOS `~/Library/Application Support/dev.PageLamp.PageLamp`, Windows `%APPDATA%\PageLamp\PageLamp\data`, Linux `$XDG_DATA_HOME/pagelamp`, or `PAGELAMP_HOME`) | so your AI app can answer questions about your courses |
| Your sources: the Canvas address and the name Canvas shows for your account, a course folder's full path, when each source last synced and its last error | the same database (and, **(v0.3)**, its backup); PageLamp doesn't give the name or the path to your AI app | to show "Connected as …" and each source's state |
| Files you ask PageLamp to download from Canvas | the `files/` folder next to the database, one folder per course | so their text can be indexed |
| **(alpha.2)** Your earlier copy of a downloaded file, when the file was downloaded again and you changed the copy | the same folder, beside the new one; it goes to the system Trash with that folder, or is kept with it, when you remove the course or the source | so that you don't lose your changes; PageLamp doesn't read this copy |
| **(alpha.2)** For each file PageLamp downloaded: a checksum (SHA-256) of it as it came from Canvas, where it was saved, and its name and folder number in Canvas | the same database; deleted when you remove the source, or with a removed course's data | to see whether you changed the copy and which file a new upload replaces, so that a sync never replaces your changes |
| Canvas access token, calendar-feed link | your operating system's keychain (macOS Keychain, Windows Credential Manager, Linux Secret Service) — never in the database, logs or AI output; **(beta.1)** on macOS as an entry that both the app and the `pagelamp` command inside it may read | to sync on your behalf |
| **(v0.3)** Your update settings, the result of the last update check, and the version you last ran | the same database | to know when the next check is due and to show "What's new" once |
| **(v0.3)** Your automatic sync setting, and when PageLamp last synced or tried to; **(alpha.4)** for each calendar feed, which version of PageLamp's feed reader last read it and when, and for which version and when an automatic sync last tried to read it again; **(beta.2)** on macOS and Linux, which sources an automatic sync left out because the system would have asked you for a password: macOS for your keychain's, Linux for your keyring's while it is locked | the same database; a feed's entry is deleted when you remove the feed, and a source is off that list once it could be read or is removed | to know when the next sync is due, and which feeds to read again after an update; and to tell you which sources wait for you |
| **(v0.3)** For each Canvas course, a list of what PageLamp didn't read and why: the title Canvas shows for the item (a tab, a module item, a page or a file), its link and a reason; and which pages and files the texts it read link to (addresses only, never a link's words) | the same database; deleted when you remove the source or, **(alpha.2)**, with a removed course's data | to tell you and your AI app what isn't in PageLamp, and to avoid reading a page again just to follow its links |
| **(alpha.2)** For a course of your course folder that your AI app may not read, or whose folder is missing: a checksum (SHA-256) of each of its files, also of files it doesn't have any more | the same database; deleted when your AI app may read the course and a sync has read its folder, when you remove the source, or with the course | to know the text again if it turns up in another folder, so that text your AI app may not read stays closed |
| **(alpha.2)** For a course of your course folder that holds files of such a course: the folder name and ID of the course for whose files PageLamp turned AI access off here (only the ID, which has the folder's name in it, once you turned it on again); and checksums (SHA-256) of the files the two courses share and, once the other course's data is deleted, of those that came from it | the same database; deleted with the course that holds the files, or when you remove the source. The checksums also go when you turn the course's AI access on | to show you why AI access is off, to know that text again in other folders, and not to turn AI access off again for the same course after you turned it on |
| **(v0.3)** A backup of the database, made before an update changes its format | `pagelamp.db.v<N>.bak` next to the database (on macOS and Linux its permissions let only your account read it); only the newest is kept, and it is deleted when you remove your last source | so a failed update can be undone. It holds the same course data as the database |
| **(alpha.2)** For each course you removed: its name and code, its ID at its source (the Canvas course ID or the folder's name) and which source it came from, why and when you removed it, when its data is to be or was deleted, your choices for deleting it, whether its downloaded files still wait for the Trash, whether Canvas restricts access to it by date, and your settings for it (AI policy and its note, AI access (and for files of which courses PageLamp turned it off, or you turned it on again), your answer about sharing its materials with AI services, whether it was hidden, the dates you set (and that you confirmed them), that you are still taking it (and until when), and its calendar's dates (and where they came from) without break labels or week topics, **(alpha.3)** and which of its materials you added to or left out of the ones its dates are read from: their IDs at their source, for a course folder the file's path in it, and the fingerprints of left-out ones that were gone); no material text and no quotes | the same database, until you undo the removal, a restore brings the course back, you choose *Forget* (or run `pagelamp course forget`), or you remove its source | so a sync doesn't add the course back, and restoring it brings your settings back |
| **(alpha.2)** The model providers you add (their kind, name and address, when you added them and the result of their last test), which model each of PageLamp's AI features would use and how hard it thinks, your monthly AI budget, for each provider which version of PageLamp's note on its use of your data you accepted, and when, and the models without a known price you accepted; **(alpha.3)** for a server on this computer, the same for its second note (about models it may run in the cloud) and whether you added it without a key, and for Ollama the models it last listed and whether each runs on this computer; **(beta.1)** which language explanations are written in (the app's or the course materials') | the same database | to use the providers you set up the way you chose |
| **(alpha.2)** API keys for model providers | your operating system's keychain, like your Canvas token — never in the database, logs or AI output | to reach the provider on your behalf |
| **(alpha.3)** Course calendars: the dates PageLamp or a model found in a course's materials (first and last day of classes, breaks, exams, weeks), as a proposal or as you accepted them. **With each date go the words it was found in, quoted word for word** (up to 300 characters), the material's title, place and link, and short names such as a break's or a week's topic; also what PageLamp could not confirm, which materials were read (their ids and fingerprints) and, if a model read them, the provider, the model and the day. Dates you type yourself have no quotes, and neither do dates copied to another course | the same database. Kept for each course: the calendar in use, at most one waiting proposal found without AI and one read by a model, the last three calendars that were replaced and proposals that PageLamp closed itself (because their words are gone, or the dates were settled in another way), always also the last one found without AI and the last one a model read, and a proposal you dismissed for 30 days (it goes at the next proposal, dismissal or sync after that). What removing the source, the course or all AI data does with them is under [Your controls](#your-controls) | to count the weeks, to show you where each date comes from, and not to propose again what you dismissed |
| **(alpha.3)** A record of each syllabus reading, also one that failed or was stopped: the provider, the model, when it was and how it ended, and which materials were read (their ids and fingerprints) or left out (their ids and titles, and why). For a reading that worked, also the model's answer: the dates it read, with their quotes | the same database: the latest 5 readings for each course, and any that a calendar above comes from | to know what a calendar was made from |
| **(alpha.4)** What PageLamp's study plans, explanations and weekly notes wrote for you, with its label (provider, model, date) and which materials were sent (their ids, never their text) | the same database; of each kind (explanations: for each course and week; plans and weekly notes: in all), the latest 5 results, the latest 5 plan drafts, and the latest 5 runs that failed or were stopped (no answer, only which materials they used or left out); a plan you chose to use is also kept as a study plan (see *Plans, explanations and weekly notes* below) | so you can read it again and see where it came from |
| **(alpha.4)** Calendar proposals your AI app sends with the MCP tool `propose_course_calendar`: the dates it found with short labels, the topics of the weeks in a schedule, short quotes of the materials' own words (up to 300 characters each) and which materials they come from; and, for today, how many proposals your AI app sent for each course (at most 3 a day) | the same database; a proposal until you accept it (it then is kept like the course calendars above, and counts as one a model read), dismiss it, a newer one from your AI app replaces it, or the course's data is deleted (after you remove the course, or with its source); one you dismissed for 30 days (it goes at the next calendar proposal, dismissal or sync after that); today's counts until the first proposal on a later day. *Remove all AI data* keeps them: your AI app wrote them, not PageLamp's AI features | so you can check a proposal before accepting it, and to limit how many your AI app sends |
| **(alpha.3)** One line per AI run, also one that failed or was stopped: when, provider, model, feature, tokens, estimated cost (with OpenRouter, what it says it charged if that is more) and how the run ended. Nothing of what was sent or answered. The *Test* of a model isn't in it | the same database; a line is deleted once it is 13 months old (at the next AI run or sync) | to show your usage (*Settings → AI usage*, or `pagelamp ai usage`) and keep runs within your monthly budget |
| **(alpha.4)** The reminders already shown (`pagelamp remind` printed them), with when each was shown (each by an id made of the reminder's kind and a deadline's id and due time, or of a date); **(beta.2)** your reminder settings (which reminders, on which day and at what time, and your answer to *Keep PageLamp in the tray and start it at login*), and which notifications you may not have seen (their ids) | the same database; shown ids more than 60 days old are removed the next time a reminder is marked shown; **(beta.2)** an id you may not have seen goes when you press *Got it* or open it, or else, once its deadline or day is over, the next time PageLamp sends a reminder | so each reminder is shown once, **(beta.2)** and one you may have missed is listed in the app |
| **(beta.1)** Whether to prepare your weekly note on Mondays, and the last Monday PageLamp asked a model for it by itself, or tried to | the same database | so PageLamp asks for it by itself at most once a Monday |
| **(beta.2)** A login item, if you turn on *Keep PageLamp in the tray and start it at login*; on macOS also a note that it couldn't be made yet, if PageLamp wasn't in your Applications folder | macOS `~/Library/LaunchAgents/dev.pagelamp.desktop.plist`; Windows the `PageLamp` value in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` (Windows may also keep a `PageLamp` value under `…\Explorer\StartupApproved\Run`); Linux `~/.config/autostart/PageLamp.desktop`; the note is in the same database | to start PageLamp in the background when you log in |
| **(alpha.4)** A calendar file you export (`pagelamp export ics`, **(beta.1)** or *Save as calendar file…* on the app's *Deadlines* page): your open deadlines from today on (title, when it is due, the course's code and name, and its link without access parameters; done ones and a calendar feed's only if you ask), your courses' final exam days and exam periods, and your study plan's tasks (title, day, minutes and the plan's AI label, not their descriptions) | where you save it; on macOS and Linux readable by you alone | so the calendar app you use can show them |

Of a Canvas assignment or quiz, PageLamp stores only the title, due date and link, **never** the
instructions or what you submitted. **(alpha.4)** It also stores whether Canvas's planner says you
handed it in, were excused from it or marked it done there, **never** grades, comments or what you
submitted. It does store the text of every file it can read in your course folder and of the files
you download: also an assignment sheet, or your own notes and drafts if you keep them there.
**(v0.3)** An assignment or a quiz can also appear, by title and link, in the
list of what wasn't read. Canvas sends each assignment's description along with the list of
assignments; PageLamp drops it and never stores it, and it never opens an assignment or a quiz. It
never reads your university password.

**(alpha.3)** After each sync of a course folder or a Canvas source, also an automatic one, PageLamp
looks through the syllabus, schedule and announcements of its courses for dates, on your computer and
without AI: nothing is sent for it. It does this for hidden and "No AI" courses too. What it finds is
a proposal on the course's *Timeline* tab, and nothing changes until you accept it.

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

- **Sync:** PageLamp connects to your LMS (read-only requests with your own token) and/or downloads
  your calendar feed. Course folders are read locally. A sync runs when you press Sync (or run
  `pagelamp sync`), and in the app also right after you add a source. Each request names PageLamp
  and its version and, **(v0.3)** to Canvas, says when PageLamp started the sync by itself, so your
  school can see that you use PageLamp. **(v0.3)** What a sync reads of a Canvas course, and what
  Canvas may record of it, is in the [README](README.md#canvas-access-tokens).
- **(v0.3) Automatic sync:** while the PageLamp app is running, it also syncs by itself, twice a
  day unless you choose once a day or off (see below). A sync that fails is tried again later. It
  never downloads files. Course folders and calendar feeds are read in full by every automatic
  sync. **(alpha.4)** After an update that reads calendar feeds differently, the next automatic sync
  reads each feed once more right away, whatever the interval (with automatic sync off, Sources
  asks you to sync instead).
  - When nobody is at the app, PageLamp checks your token and asks Canvas only for your course
    list (with each course's syllabus), your deadlines and your courses' announcements. It makes
    no request for a course's modules, pages, file list or assignments. Canvas keeps its own
    records, and we can't promise that these requests leave none.
  - When you open PageLamp, come back to its window and click or type (scrolling doesn't count),
    close "What's new", or change this setting, and the last full sync is old enough or a newly
    found course hasn't been read yet, it runs the same sync as the Sync button. A window that only
    comes to the front doesn't count. Canvas may record a full sync as your activity in each course,
    as it would if you pressed Sync yourself.
  - PageLamp's MCP server gives your AI app no way to start a sync and tells it not to run one
    for you. PageLamp doesn't sync by itself while its app is closed.
- **When you ask your AI app a question:** your AI app (Claude, ChatGPT, Codex, …) reads the course
  information it needs from PageLamp on your computer and sends it to that AI provider **under your
  own account and that provider's terms**. That includes dated entries that belong to no course
  (your own Canvas planner notes and calendar events, and any other entry of your calendar feed),
  the note you type with a course's AI policy, and the state of your sources: the Canvas address or
  the course folder's own name, when it last synced and its last error. What the provider stores or
  uses for training depends on your account settings with them — check them. **(alpha.2)** With it
  go your computer's date and time and its difference from UTC (not the name of your time zone), so
  that your AI app names the right day for a deadline. **(alpha.3)** For a course whose dates a
  model read, so do the provider, the model, when it read them and whether it ran on your computer.
  **(alpha.4)** With a deadline goes whether it is done, and whether you or Canvas says so (not why
  Canvas does).
- **(alpha.3) When you let PageLamp read a syllabus with AI** (*Read the syllabus with AI* on a
  course's *Timeline* tab, *Read syllabi with AI* on the *Courses* page, or `pagelamp course
  calendar <course> --read`): PageLamp sends the course information below to the model you chose
  under *Settings → AI models*. It does so only when you start it, and only after you have accepted
  the note on what that service receives. In v0.3.0-alpha.3 this is the only PageLamp feature that
  uses a model; **(alpha.4)** study plans, explanations and weekly notes use one too (see below).
  - **For which courses.** A model in the cloud gets nothing of a course until you have answered
    *Yes, it's allowed* to the question whether this course's materials may be shared with AI
    services. A model on this computer can read a course whatever you answered. No model reads a
    course that is hidden, that is marked "No AI", or whose AI access is off.
  - **What is sent.** The text of the materials most likely to hold the dates (announcements among
    them), and of those you add, as far as they fit, and passages with dates from other materials,
    each with the material's title and place. *Materials to read dates from* on the *Timeline* tab
    lists them before anything is sent, and you can leave any of them out. With the text go the
    course's name, today's date, its term and session with their dates, the names and unlock dates
    of its modules, the titles and posting dates of its week-numbered materials (also ones whose
    text isn't read), and the titles and dates of its class events (these can include a deadline
    that PageLamp doesn't recognize as an assignment, a quiz or an exam).
  - **To whom, with an API key.** To that provider (for example OpenAI, Anthropic or Google) under
    your API account and its terms. What it keeps or uses for training depends on those terms and
    your settings with it; on the free tier of Google's Gemini API, Google may use what is sent to
    improve its products and people may read it. OpenRouter passes the text on to the company that
    runs the model; PageLamp asks it to use only companies that don't collect the data.
  - **With a model on this computer** (Ollama or LM Studio), nothing leaves it, unless the model
    server passes the text on to the cloud. PageLamp asks Ollama which of its models do whenever it
    lists them (in *Settings*, for example) and again before each reading; a model that Ollama
    doesn't list counts as in the cloud, and if Ollama doesn't answer, nothing is sent. PageLamp
    trusts that LM Studio runs its models here. Any other server you add by its address counts as in
    the cloud, also on this computer, and so does Ollama or LM Studio at the address of another
    computer.
  - **How often.** If a call fails, PageLamp can send the same text again: up to twice more in a
    simpler answer format, and once to ask for a corrected answer, each of these requests with up to
    three tries. *Stop* ends a reading, and so does taking back *Yes, it's allowed* while a model in
    the cloud reads: nothing more is sent, and no dates are kept from it. What was already sent
    can't be taken back.
- **(alpha.4) Plans, explanations and weekly notes** (*Plan your study*, `pagelamp plan`; *Explain a
  week*, `pagelamp explain <course>`; and the *Weekly note*, `pagelamp note`; the app has screens for
  them from **(beta.1)** on): PageLamp sends the model you chose only what that feature needs, and
  only after you have accepted the note on what that service receives. Each runs only when you start
  it; **(beta.1)** a weekly note can also be prepared by itself on Mondays, only if you turn that on
  with a model you added yourself (see below). Plans and weekly notes send the structure of your
  courses, never material text. Explanations send material text: to a model in the cloud only that
  of a course you answered *Yes, it's allowed* for. Where it goes with an API key or a model on this
  computer is as for a syllabus reading (above), and PageLamp asks Ollama which of its models run in
  the cloud before each plan, explanation or weekly note too.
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
    it belongs to one of those, and sends it like the others. A deadline that is done
    (you marked it done, or Canvas says you handed it in, were excused from it or marked it done
    there) isn't sent, whether a course is linked to it or not. Of a break only its kind is sent,
    not the name your course gives it. Courses whose AI access is off, whose AI policy is "No AI" or
    that you haven't answered *Yes, it's allowed* for are planned from this structure too, also
    with a model in the cloud; hidden and removed courses are left out. If you hide or remove one
    while a plan or a weekly note is being written, nothing is sent again and the result isn't kept.
    A plan's request also holds today's date, the days the plan covers, your study hours, your days
    off and what you type in *Anything to focus on?* (`--note`, up to 500 characters), which is not
    kept.
  - *Explain a week* (`pagelamp explain <course>`) sends the text of one week of a course's
    materials (or of its last 14 days' materials when the course's weeks aren't known), with the
    course's name, the week number and the materials' titles. It never runs for a hidden course or
    a course whose AI access you turned off or whose AI policy is "No AI", and with a model in the
    cloud only for a course you answered *Yes, it's allowed* for: until then nothing of it is sent,
    and changing the answer stops it like a reading: nothing more is sent, and no explanation is
    kept from it. An explanation that waits for your answer lists the materials it would send. It
    leaves out links to other sites, materials without readable text, materials whose titles look
    like graded work (assignments, quizzes, exams…) unless you include them (`--include`), and
    whatever goes over its length limit.
  - The *Weekly note* (`pagelamp note`) sends the same kind of structure, never material text,
    whatever each course's AI settings or sharing answer, for the days the note covers (today and
    the next 7 days) and with their dates: your visible, active courses (also with the number of the
    week that begins next Monday), the deadlines (not the classes, nor those that are
    done) on those days of your other visible courses, the deadlines that no course is linked to (as
    for a plan), and your study plans' progress (how many of the last 7 days' items you ticked, in
    your plan and in those it replaced in these days, with the day they are counted from when all of
    these plans are newer than that, and today's items' titles and whether they're ticked).
    You start it with `pagelamp note`, **(beta.1)** or in the app with *Write my weekly note*
    (*Write a new note* once you have one). **(beta.1)** If you turn on *Prepare my weekly note on
    Mondays* in the app (in v0.3.0-beta.1: *when I open PageLamp on Monday*), which works only with
    a model you added yourself (an API key or a model on this computer), PageLamp also starts it
    itself on Mondays while it runs (at launch, or within the hour if it's already running), unless
    you already wrote one that day: one try a Monday whatever the result, and never when its
    estimated cost would take you over your monthly budget (a model without a known price isn't
    limited by the budget). If PageLamp is closed before it has asked the model, nothing was sent,
    and it tries again at the next start that Monday.
- **(alpha.4) Reminders** stay on your computer: PageLamp works them out from what it already has,
  with no model and no network request. `pagelamp remind` prints the reminders that are due and marks
  them shown. A reminder holds only a course code (or the course's name if it has no code) with a
  deadline's title and when it is due, or a count of deadlines or of today's plan items; the weekly
  digest also lists your courses with their week and the titles of this week's materials. Neither
  holds the text of your materials. Hidden and removed courses get no deadline reminders, nor do
  deadlines that are done. **(beta.2)** The app shows reminders as notifications, only if you turned
  them on (see below). The one notification you get when you turn them on only says that they are on.
  The tray icon and the login item make no network requests of their own.
- **(alpha.4) A calendar file you export** is made on your computer, with no model and no network
  request, and holds no text of your materials, no grades and nothing a plan's tasks say beyond
  their titles. It is a copy outside PageLamp's data folder: PageLamp doesn't update or delete it,
  and *Delete everything* below doesn't remove it. Importing it into a calendar that syncs (iCloud,
  Google, Outlook and the like) sends what is in it to that service.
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
  feed once to check it. In the app, a sync of the new source follows.
- **A calendar feed that redirects:** PageLamp follows the redirect, to https addresses only, and
  so contacts the server the feed names.
- **Installing on Windows:** if your computer doesn't have Microsoft's WebView2 runtime (Windows
  11 comes with it), the installer is set to download it from Microsoft.
- **(alpha.2) Model providers:** when you add a model provider or replace its key (**(alpha.3)**
  under *Settings → AI models*, or with `pagelamp ai add` and `ai update-key`), PageLamp asks the
  address given for it for its list of models, with its API key if it has one, before it saves
  anything. None of this sends course data; that goes to a provider only as described above. Every
  request to a provider, also a reading, names PageLamp and its version.
  - `pagelamp ai models` asks for that list again, and so does `pagelamp ai use` unless you add
    `--no-check`. **(alpha.3)** The app asks each provider whose note you accepted when you open
    *Settings* (again after 5 minutes at the earliest, unless it got no list or was restarted), and
    once you accept the note or replace the key. While *Settings* is open, it also looks for Ollama
    and LM Studio on this computer.
  - *Test* (**(alpha.3)** next to the model, or `pagelamp ai test`) sends the model a tiny request
    without course data. PageLamp may send it again if the call fails, with a simpler answer format,
    or once to ask for a corrected answer. The provider can bill it, but it isn't in PageLamp's
    usage list or budget.
  - A provider on this computer (such as Ollama) is reached on this computer, unless you gave it the
    address of another one; if it runs the model in the cloud, it passes the test on to there.
- Nothing else. The PageLamp app, the `pagelamp` command and the MCP server contact no other
  server.

## Your controls

- **Per course:** turn off *"Let my AI app read this course's materials"*, or mark the course's AI
  policy as "No AI" — PageLamp then shares no material text for that course (deadlines, structure
  and your study plan remain available for planning). CLI: `pagelamp course ai-access <course> off`.
- **Hide a course** to keep it out of your AI app: `pagelamp course hide <course>`. Your AI app then
  can't list or search it or read its materials, announcements and deadlines. **v0.1.0 and
  v0.3.0-alpha.1 still give it the tasks for that course in your saved study plan;** **(alpha.2)**
  these are left out too, if the plan names the course by its id, as PageLamp gives it to your AI
  app, or by a code or name that PageLamp recognises. A task that names the course in another way,
  or no course at all, can still reach your AI app. It can also see how many courses are hidden (not
  which), and calendar-feed entries that PageLamp couldn't match to the course. **(alpha.2)** Its
  dates can still set the weeks of the other courses of its school session, and you can copy them to
  those courses; your AI app is never told which course they come from (dates it lends are described
  as another course's of the same session, and copied dates as your own).
- **If you rename, move or lose sight of a course's folder:** **v0.1.0 and v0.3.0-alpha.1 forget
  these settings.** When a sync doesn't find the folder under its name, they delete the course with
  everything you set for it, and your AI app can read it again when the folder is back or has its
  new name. With those versions, check both settings after you change something in your course
  folder. **(alpha.2)** PageLamp keeps a course you set something for as "Folder not found", without
  its materials, until its folder is back or you remove it (one you set nothing for is deleted;
  **(alpha.3)** not while dates that AI read for it wait for your answer), and a folder that clearly
  is the same course under a new name keeps the settings. **If no folder is
  left in the course folder at all** (you moved or deleted them all, or the disk isn't connected),
  nothing changes: the courses keep their text, and your AI app can read it as before. If files of a
  course your AI app may not read (also one you removed, until its data is deleted) turn up in
  another folder of the same course folder, PageLamp turns AI access off for the course they are in
  now, before any of their text can be read. The sync says so, and the course's AI access setting
  says why for as long as it is off for this reason. You can turn it on: then it stays on, also when
  more files of the same course follow. For a new folder, or one with a new name, a copy of one file
  is enough. For a course you already had, the file must be gone from the first course: **a copy
  that both have stays readable in the second**, because it can be a handout of both, until the
  first one doesn't have it any more. A file that a sync had found in both before you closed the
  first one, or before you updated to v0.3.0-alpha.2, stays readable in the second also after that:
  turn AI access off there too if you don't want it. If the first course has a changed version in
  its place, a copy that an earlier sync already found stays readable too. PageLamp knows files by
  their content, so a file you changed in between isn't recognised. Nor are files in another course
  folder, or the files of a course you removed, once its data is deleted, except those in a course
  that PageLamp had closed for them. If you let your AI app read the first course, even for a while,
  PageLamp forgets the files that course doesn't have any more: **in the next folder such a file
  moves to, your AI app can read it.** And PageLamp doesn't look for such files in a course you
  closed to your AI app yourself (marked "No AI", or with AI access turned off): what moved into it
  can be read once you change that.
- **(alpha.2) Sharing a course's materials with AI services:** your answer for each course, for
  example from the syllabus: *Yes, it's allowed*, *Not sure* or *No, it's not allowed*.
  **(alpha.3)** You give it on the course's *AI policy* tab, and PageLamp asks before the first
  reading with a model in the cloud; or use `pagelamp course sharing <course>
  allowed|not-sure|not-allowed`. Only with *Yes, it's allowed* do models in the cloud that PageLamp
  itself runs get that course's material text; with any other answer, or none, they don't. Models on
  this computer and your own AI app aren't affected. You can change the answer at any time.
- **(v0.3) Automatic sync:** *Sources & sync → Automatic sync* (Off, Once a day, Twice a day).
  With it off, PageLamp syncs only when you start it: you press Sync, add a source, download a
  course's files or, **(alpha.2)**, restore a removed course. CLI: `pagelamp sync --auto off`.
- **(v0.3) Update checks:** *Settings → Updates → Check for updates automatically*. With it off,
  PageLamp never checks on its own; *Check now* still works.
- **Files in the download folder:** you can open the `files/` folder, write in a downloaded file or
  put files of your own there. **v0.1.0 and v0.3.0-alpha.1 delete such files for good:** a full
  sync deletes every file directly in a course's folder there that it doesn't know (your own
  files, a copy you saved under another name, and the copy of a file that Canvas no longer lists),
  and a new version of a file replaces the copy you wrote in. With those versions, keep your own
  files and your annotated copies somewhere else. **(alpha.2)** A sync deletes none of them.
  - **(alpha.2)** When you download files again and one has a new version, the copy PageLamp
    downloaded before goes to the system Trash if it is unchanged. If you changed it, it stays
    beside the new one, if need be as "… (my copy)", and the sync says so. PageLamp also keeps a
    copy when it can't tell. It can't for files an earlier version downloaded; if the instructor
    replaced such a file by a new upload, both copies stay and the sync doesn't mention it. The same
    goes for any replaced file while the course's Files list is hidden or can't be read.
  - **(alpha.2)** The copy of a file that Canvas no longer lists for you stays on your computer, and
    PageLamp stops using its text. The text it already has stays in use while Canvas still names the
    file (a locked one, for example), if PageLamp knew it only from a link, and if the course's
    Files list is hidden or couldn't be read: PageLamp then can't tell that the file is gone.
  - **(alpha.2)** PageLamp reads a downloaded file once for each version. When it is downloaded
    again later, PageLamp reads the fresh copy, not the one you changed. If you write in a file
    before it was read (because the sync was stopped, or the text couldn't be read and is tried
    again), what you wrote counts as the course's text, which your AI app can read.
- **(beta.2) Reminder notifications, the tray icon and starting at login**: off until you answer
  *Yes, remind me* in onboarding or turn on *Settings → Reminders → Keep PageLamp in the tray and
  start it at login*. Until then, reminders that came due show only inside PageLamp, under *Since you last opened PageLamp*. With it on,
  PageLamp shows a tray icon (on Linux only if an AppIndicator library is installed), closing its
  window keeps it running, and a login item (see the table above) starts it in the background, in
  the tray, when you log in. No system tells PageLamp whether you saw a notification, so what it
  sent is listed once more under *Since you last opened PageLamp* until you press *Got it*. You can
  then turn reminders for deadlines, your week and today's study plan on or off one by one (the first
  two are on by default). In the tray, PageLamp does what it does with its window open: the
  automatic sync, and the weekly note for Mondays if you turned that on. Turning the switch off stops the
  notifications and removes the tray icon and the login item; from the next time you open
  PageLamp, reminders that are still due show only inside it, under *Since you last opened
  PageLamp*. Uninstalling PageLamp removes the login item on Windows. On macOS and Linux it stays
  behind: turn the switch off before you delete PageLamp, or delete that file yourself.
- **(alpha.4) Plans, explanations and weekly notes:** `pagelamp explain <course> --delete <N>` and
  `pagelamp note --delete <N>` remove one explanation or weekly note (`--saved` lists them with their
  numbers), **(beta.1)** and so does *Delete…* in the app. **(beta.1)** Turn off *Settings → Weekly note →
  Prepare my weekly note on Mondays* to stop the Monday note. A plan you chose to
  use (`pagelamp plan --save` or `--accept <id>`, **(beta.1)** or *Use this plan* in the app) becomes
  your study plan, and earlier ones stay: PageLamp keeps the latest 50 study plans, its own and
  those your AI app saved. *Remove all AI data* keeps them all, PageLamp's with their AI label. Removing a course or a source doesn't delete
  the weekly notes or plan drafts that mention it or its courses; but a plan draft with a hidden or
  removed course of a source goes with that source.
- **Remove a source** (`pagelamp sources remove <id>` or *Sources & sync → Remove*) deletes what was
  synced from it — its courses with your AI-policy and term settings for them (course folder and
  Canvas), **(alpha.3)** their calendars and proposals with their quotes, also what a model read,
  its deadlines and events (calendar feed) — plus its token or feed link in the keychain.
  Your own course folder and anything in Canvas or your LMS calendar are never changed. **v0.1.0 and
  v0.3.0-alpha.1 can leave remains of the deleted text inside the database file;** **(alpha.2)**
  PageLamp overwrites it and then rewrites the file, which also clears what earlier syncs and
  versions left there. If that isn't possible just then, for example because the disk is full, it
  tries again at the next sync, or at the next start when no source is left. The same happens when
  the data of a removed course is deleted. Your saved study plans stay, with their tasks for its
  courses, and your AI app can read the newest one, until you delete the data folder. **(alpha.2)**
  The tasks of courses that you had hidden or removed go with the source, except one that could also
  be for a course you can see. **(v0.3)** The pre-update backup, if there is one, still holds the
  source's courses until you remove your last source. For Canvas, the download folders of its
  courses go too, with everything in them, also files you put there yourself. **v0.1.0 and
  v0.3.0-alpha.1 delete these folders for good;** copy what you want to keep somewhere else first.
  **(alpha.2)** PageLamp moves them to the system Trash (the Recycle Bin on Windows), and nothing in
  them is deleted for good. The app says before you confirm how many files that is, and afterwards
  where each folder is (so does the command). A folder the Trash refuses stays in the data folder's
  `files/`, under a name that ends in `(kept)`, as do files you chose to keep when you removed a
  course: PageLamp never changes or deletes such a folder again, also if you add the same source
  later. If a folder can't be renamed either (for example because a file in it is open), it stays
  under its own name, and PageLamp uses it again if you add the source again. A folder that you
  replaced with a link stays as it is (if you add the source again, its downloads go through the
  link again), and so does one that a course of another source uses, until no course uses it (one
  you removed does until its data is deleted). If `files/` itself can't be read, because it is on a
  disk that isn't connected, nothing in it changes, and PageLamp names only that folder. If Windows
  asks whether to delete a folder for good because the Recycle Bin can't hold it, answer *No*:
  PageLamp then keeps it, as above. If the token or feed link can't be deleted from the keychain,
  the app and the command say so.
- **(alpha.2) Remove a course** (*Remove from PageLamp…* on the course's *Settings* tab, *Review
  past courses…* next to *Past courses* for several at once, or `pagelamp course remove <course>`)
  takes it out of every list and your AI app at once and stops syncing it. Unless you tick *Delete
  now instead of in 7 days* (`--now`), nothing is deleted for 7 days, and *Undo* in *Settings →
  Removed courses* (or `pagelamp course restore <id>`; `pagelamp course removed` lists removed
  courses and their ids) puts it back. After that, at the next sync (or at once with *Delete now* in
  *Removed courses*, or `pagelamp course purge <id>`), PageLamp deletes the course's data: its
  modules, materials and announcements with their text and search index, the deadlines synced with
  it, and its calendars and proposals with their quotes, also what a model read, **(alpha.4)** and the
  explanations PageLamp wrote for it. **(alpha.4)** It can do this at any time after the 7 days, at the
  latest when it next starts or syncs. Calendar-feed
  events linked to it aren't deleted: they lose that link, and those that name the course's code,
  also with an ending like H1 or Y5 after it (PHYS100H1 for PHYS100), are hidden while PageLamp
  remembers the removal. Your study plan keeps its items for the course, hidden for as long, or
  until you remove the course's source (see *Remove a source* above). For Canvas courses, the
  course's download folder goes to the system Trash (the Recycle Bin on Windows) with everything in
  it, also files you put there yourself, unless you tick *Keep downloaded files* (`--keep-files`):
  then it stays in the data folder's `files/`, under a name that ends in `(kept)`. Before you
  confirm, the app says how many files are in the folder and where they go (so does `pagelamp course
  remove --dry-run`), and names a folder in which it couldn't read everything. PageLamp never
  changes or deletes a `(kept)` folder again, not even when you restore the course or remove its
  source; delete it yourself when you no longer need it. If the course's folder can't be renamed
  (for example because a file in it is open), or the data folder's `files/` can't be read (for
  example because it is on a disk that isn't connected), the course's data isn't deleted yet, and
  PageLamp tries again at each sync **(alpha.4)** and each start. If you don't tick it and the move to
  the Trash fails, the files stay where they are and PageLamp tries again at each sync **(alpha.4)**
  and each start; before the course can come back, it tries the Trash once more and otherwise keeps
  the files in a folder whose name ends in `(kept)`. Files you put back from the Trash yourself are
  kept the same way. If Windows asks whether to delete the folder for good because the Recycle Bin
  can't hold it, answer *No*: the files stay, and Windows can ask again at the next sync **(alpha.4)**
  or start. Files stay where they are if you replaced the course's folder with a link, or as long as
  a course of another source uses the same folder. PageLamp deletes the folder for good, with
  everything in it, only if you choose *Delete files permanently* after a move to the Trash failed
  (or `pagelamp course purge --permanent`). If you remove the course's Canvas source first, the
  folder goes to the Trash or gets a `(kept)` name, as above. Your own course folder and anything in
  Canvas are never changed. PageLamp ignores the folder of a course you removed from your own course
  folder; if you rename it, the next sync adds it as a new course. *Also delete the pre-update
  backup* (`--delete-backup`) deletes that backup for good when the course's data is deleted (an
  undo keeps it; if deleting it fails, PageLamp tries again at each start and each sync); without it
  the backup is kept. The backup is a copy of your whole database from before the last update, so it
  holds every course you had then, not just this one; the box is ticked by default (and `pagelamp
  course remove --dry-run` suggests `--delete-backup`) once the backup is 14 days old. A small
  record of the course stays (see the table above) until you choose *Forget* (`pagelamp course
  forget <id>`), a restore brings the course back, or you remove its source. *Forget* deletes your
  settings for the course too: if its source still lists it, the next sync adds it back with default
  settings, and your AI app can read it. *Restore* (`pagelamp course restore <id>`) also tries to
  bring back a course whose data was deleted, by syncing it again, and puts your saved settings
  back; it can't if Canvas no longer lists the course or restricts access to it, or while Canvas
  can't be reached. Its files come back as not downloaded, and announcements older than a year don't
  come back.
- **(alpha.2) Model providers:** *Remove* at a provider under *Settings → AI models* **(alpha.3)**,
  or `pagelamp ai remove <provider>`, deletes the provider, its API key in the keychain and the
  model choices that use it, **(alpha.3)** and the notes and unpriced models you accepted for it and
  its model list. The key goes first: if the keychain doesn't let PageLamp delete it, nothing
  changes, and PageLamp says so. The usage history stays. **(alpha.3)** You choose the model, and
  set or switch off the monthly budget (5 US dollars at first), in the same place.
- **(alpha.2) Remove all AI data** (the button at the end of *Settings → AI models* **(alpha.3)**,
  or `pagelamp ai remove --all`) deletes:
  - every provider, every API key and every AI setting;
  - **(alpha.3)** the usage history, the record of every reading with the model's answer, and the
    calendars a model read that aren't in use: waiting, dismissed or replaced ones;
  - **(alpha.4)** the explanations, weekly notes and plan drafts PageLamp wrote, and the runs it keeps
    that failed or were stopped;
  - the pre-update backup of the database, which may hold them. You can't go back to the earlier
    version with it then.

  **(alpha.3)** Then PageLamp rewrites the database file, so that the deleted text isn't left inside
  it (if that isn't possible just then, it tries again at the next sync). A course calendar you
  accepted stays, with its quotes and the note which model read it; so do proposals that
  PageLamp found without AI, your courses and your answers about sharing, **(alpha.4)** your study
  plans (PageLamp's with their AI label), and the calendar proposals your AI app sent with
  `propose_course_calendar`, which your AI app wrote, not PageLamp's AI features. A provider whose key the
  keychain doesn't let PageLamp delete also stays, and so does one added while this runs: PageLamp
  names it, and you can run this again.
- **Delete everything:** remove each source first (so its token or feed link is deleted from the
  keychain) and, **(alpha.2)** if you added model providers, use *Remove all AI data* under
  *Settings → AI models* **(alpha.3)** or run `pagelamp ai remove --all` (so their API keys are
  deleted from it), take PageLamp out of your AI app's settings and quit that app (it would start
  PageLamp again, which makes a new data folder), then quit PageLamp and delete the data folder
  above. **(alpha.4)** Delete any calendar file you exported where you saved it, and its events from
  a calendar you imported it into. **(alpha.2)** Also empty the system Trash (the Recycle Bin on
  Windows): that is where the download folders of a source or a course you removed go, and replaced
  copies of downloaded files.
  Uninstalling the app doesn't do this. The database, downloaded files (**(alpha.2)** also those you
  kept from removed courses), **(v0.3)** the backup, the logs and the list of course names stay
  until you delete the folder. Your Canvas token or feed link isn't in that folder: it stays in your
  system's keychain, under the service name `dev.pagelamp` (**(beta.1)** on macOS that or
  `dev.pagelamp.shared`; search for `dev.pagelamp` in Keychain Access to find both), until you
  remove the source in PageLamp or delete the entry there yourself. **(alpha.2)** So do your
  providers' API keys (entries named `llm:` and the provider's id), until you remove the provider in
  PageLamp or delete the entry yourself; removing a source doesn't delete them. The desktop app also
  keeps its display preferences (such as theme, language, **(v0.3)** transparency and contrast, which lists are open,
  that the first-run setup is done, and when you ticked "I understand" under the note on AI) in its
  own app storage under `dev.pagelamp.desktop`; they contain no course data.

## AI disclosure

PageLamp does not generate content itself in v0.1.0 to v0.3.0-alpha.2. **(alpha.3)** It can let a
model you choose read a course's dates from its syllabus. Those dates are labelled AI-generated,
with the provider, the model and the day. After you accept them, the course still says which model
read them, until you save dates of your own under *Course dates*. (`pagelamp course calendar
<course> --confirm` makes them yours too, but only while PageLamp isn't sure of them.) **AI can be
wrong, or miss a date:** each date shows the words it comes from, so compare it with the outline
before you accept it. Your course materials, and what is derived from them, also by AI, remain your
institution's and your instructors'.

**(alpha.4)** It can also write study plans, explanations of a week's materials and weekly notes with
such a model. They carry the same label, and PageLamp drops plan tasks (or only their description)
and parts of weekly notes whose wording looks like doing graded work (such as "Write A2's answers").

Text your AI app produces is AI-generated by that app. PageLamp tells your AI app to cite course
sources, tutor rather than produce graded work, and respect each course's AI policy — but you are
responsible for following your course and university rules.

## Logs and diagnostic reports

PageLamp writes log files only on your computer, in the `logs/` folder of your data folder, and
keeps 7 days of them: each time it starts, it deletes the older ones. A short record of the last
crash (`logs/last-crash.json`: time, version, a redacted message and the place in the code) stays
until you dismiss the crash notice in the app or a later crash replaces it. Logs record what
PageLamp did (e.g. "synced 5 courses", request paths and status codes, and when your AI app
connected, its name and version and how many times it used PageLamp, never what it asked; from v0.3,
for each sync it starts by itself, whether you were at the app and the kind of thing that showed it,
such as "a key", never which one) — never tokens, API keys, calendar-feed links, signed download
links, course text or **(alpha.3)** what was sent to a model or what it answered; your home folder
is shown as `~`. A diagnostic report (*Copy diagnostic report* in the app, or `pagelamp report`) is
created only when you ask for it, shows you its full content first (with `--out <file>` the command
writes it to that file instead: read it before you share it), and replaces course names with "Course
1", "Course 2". It contains PageLamp's version, your operating system and processor type, where your
data folder is (your home folder shown as `~`), the database's format version and whether the
database and the keychain can be used, how many courses (and hidden courses), materials and events
you have, whether Claude Desktop, Claude Code and Codex have PageLamp in their settings (yes or no;
nothing else is taken from their files), each source's kind, whether its last sync worked, when it
last synced and its last error code (never its address, name or ID), the last crash and the last 200
log lines. After `pagelamp sync -v` (or with `PAGELAMP_LOG=debug`) the log also has names of files
and pages and Canvas course IDs, and the report doesn't replace those: read it before you share it.
From v0.3 it also lists the result of the last update check and of the last database update and
backup, as codes only, whether the file reader can run, and how many files couldn't be read, by
reason. **(alpha.2)** It also lists the kinds of model provider you added (never their names,
addresses or keys), whether each one's key is in the keychain if it needs one, whether model servers
on this computer answer, how many courses' Canvas terms PageLamp rejected as longer than a teaching
term, and how many removed courses still wait to be deleted or for their files to go to the Trash.
**(alpha.4)** It also gives the Codex version PageLamp pins and any it installed, says the Claude plan
isn't in this build, and counts PageLamp's AI runs of the last 13 months by outcome and the failed
runs it keeps by kind (never model names, prompts or answers). Nothing is ever sent automatically — you decide whether to share a report, e.g. in a GitHub issue.

To replace names of courses you have since renamed or removed, PageLamp keeps a small list of course
names, codes, folder names and PageLamp's IDs of the courses (a Canvas course's has your Canvas
address in it) in `course-aliases.json` in your data folder (on macOS and Linux its permissions let
only your account read it; it is never included in a report). An entry is deleted the first time
PageLamp starts or syncs once the course was last seen 30 days ago. **(alpha.2)** If you answer *Not
now* when PageLamp suggests removing courses, it keeps the IDs of those courses in its database
until you answer so again, also after you remove their source.

## Questions

Open an issue at https://github.com/Euswbnix/pagelamp/issues (don't include personal data), or see
[SECURITY.md](SECURITY.md) for security reports.
