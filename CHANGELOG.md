# Changelog

All notable changes are listed here. The project follows [Semantic Versioning](https://semver.org/)
(0.x: anything may change between minor versions).

## [Unreleased]

## [0.3.0-beta.2] — 2026-12-24

The second beta of v0.3.

### Added
- Reminders as notifications. They are off until you say yes, after the first sync or under *Settings
  → Reminders*: two days and one day before a deadline, a summary of your week on the day and at the
  time you choose, and, if you want, what your study plan has for today. PageLamp then stays in the
  tray (on a Mac, in the menu bar) when you close its window, and starts there when you log in. The
  automatic sync goes on in the tray, and so does Monday's note if you turned that on.
- What was sent as a notification is also listed in the app, under *Since you last opened PageLamp*,
  until you press *Got it*: no system tells PageLamp whether you saw it. With reminders off, what
  came due shows only there.

### Changed
- The setting for the weekly note is now called *Prepare my weekly note on Mondays*. With reminders on,
  PageLamp also writes it on a Monday on which you don't open it.
- On a Mac, PageLamp no longer brings up the question for your keychain's password by itself. macOS
  asks it when PageLamp reads a token, feed link or API key that another program stored, such as a
  `pagelamp` you installed on its own. Until now it could appear when PageLamp synced by itself,
  when you only opened the *Courses* page or *Settings*, or on Mondays before the weekly note. Now
  an automatic sync leaves such a source out: *Sources & sync* and *Courses* say that it is waiting
  for you, with a button that syncs it and lets macOS ask. Meanwhile an error it had before, such as
  an expired token, is shown nowhere. *Settings → AI models* says so of a key, and Monday's note
  isn't written until you have answered. Entering the token, link or key again ends the question.
- On Linux, PageLamp no longer brings up the window for your keyring's password by itself while the
  keyring is locked, as it can be after an automatic login. An automatic sync leaves out the sources
  whose token or link is in it, and *Sync now* asks you to unlock it.

### Fixed
- On Windows, PageLamp no longer takes more memory by the minute while it is left open with many
  deadlines.
- "Today" and "Tomorrow" are right again within a minute after the computer slept over midnight.
  Until now the page could go on with the day before.

## [0.3.0-beta.1] — 2026-12-24

The first beta of v0.3.

### Added
- A Deadlines page in the app: the open deadlines of all your courses by day, for the next 30 or 120
  days, and folded below them those that are past without a tick and those that are done, with who
  says so (you, or Canvas). The next 30 days' exams are above them. *Save as calendar file…* writes
  what `pagelamp export ics` writes.
- Deadlines can be ticked off there, under *This week* and on a course's *Deadlines* tab.
- The app's screens for what a model you set up can write, until now only on the command line: *Plan
  with PageLamp…* beside your study plan, whose tasks can be ticked off; the *Explain* tab of a
  course; and the *Weekly note* on the *Courses* page. *Settings* has a model for each of them and
  the language of explanations.
- *Settings → Weekly note → Prepare my weekly note when I open PageLamp on Monday*: off until you
  turn it on, and only with your own API key or a model on your computer. PageLamp then writes the
  note by itself once each Monday, also when it was open already, and never over your monthly budget
  (which can't hold back a model that PageLamp has no price for). If you close PageLamp while it is
  still gathering, it writes the note at the next start that Monday. If you close it after it asked
  the model, it doesn't ask again: it says that the note was cut off, and you can write it yourself.

### Changed
- *This week* lists only what is still open. What was due earlier today stays there until midnight,
  and on a course's *Deadlines* tab under *Coming up*.
- On a Mac, a token, feed link or API key that you add or replace is stored so that both the app and
  the `pagelamp` command inside it may read it. Until now each was a program of its own to the
  keychain, and macOS could ask for its password when one read what the other had stored. What an
  earlier version stored stays as it is, and macOS can still ask for that, as for what a `pagelamp`
  that you installed on its own stores. The new entries have the service name `dev.pagelamp.shared`:
  v0.3.0-alpha.4 and earlier don't find them and need the token, link or key again.
- `pagelamp course calendar` also says on which day a model read a course's dates.

### Fixed
- A study plan that PageLamp wrote with a model, and whose label with the model's name can't be
  read, is still called AI-generated: in the calendar file, which said that your AI app had made it,
  and on the *Courses* page, which didn't say so.

## [0.3.0-alpha.4] — 2026-12-23

The fourth pre-release of v0.3.

### Added
- Study plans (`pagelamp plan`), weekly explanations (`pagelamp explain <course>`) and the weekly
  note (`pagelamp note`) use the model you set up for them, like syllabus reading. Plans and notes
  send no material text. The app's screens for them are still turned off (see
  [PRIVACY.md](PRIVACY.md)). `--saved` lists the explanations of a course and the notes PageLamp
  keeps, numbered, and `--delete N` deletes one: it shows which one and asks first (`--yes` for
  scripts).
- Deadlines can be marked done. `pagelamp deadlines` lists the deadlines of the coming days,
  numbered: `--done N` marks one done, `--reopen N` undoes it, and `--all` lists the done ones too.
  What Canvas's planner says counts too: a deadline you handed in, were excused from or marked done
  there is done, until Canvas says otherwise (a teacher asks for it again, say). Done deadlines are
  left out of reminders, the weekly digest and note, study plans and the courses' next deadline,
  and your AI app sees which deadlines are done.
- Exams ahead: each course's final exam day, or else its exam period, from the course's own dates
  (read from its materials, typed in or copied), above the deadlines in `pagelamp deadlines`. When
  you gave only the end of exams, that end is shown. Dates PageLamp doubts, or copied from another
  course, say to check them.
- Export to a calendar app: `pagelamp export ics` writes an iCalendar file of the open deadlines,
  the exams ahead and the study plan's tasks from today on, to import into the calendar app you
  use; importing a newer file updates the same events. A calendar feed's deadlines, which your
  calendar has already, and done ones go in only when you ask. No material text goes in, and
  PageLamp doesn't update or delete the file.
- `pagelamp remind` prints the reminders that are due: a deadline 48 and 24 hours before it is
  due, and on Mondays at 9:00 how many deadlines your week has (`--digest` prints the weekly digest
  now). It prints nothing when nothing is due, so it can run from cron, and a reminder it printed
  isn't shown again. Deadlines of hidden and removed courses, and done ones, get no reminder.
- Your AI app can propose a course's dates. With PageLamp's new MCP tool `propose_course_calendar`
  (and the `course_calendar` prompt) it reads the course's materials and sends the dates they give,
  each with the words it comes from. PageLamp checks every date against those words and keeps only
  the dates they state, as a proposal on the course's *Timeline* tab and in `pagelamp course
  calendar`. Nothing changes until you accept it there. Your AI app can't propose dates for a
  course whose materials it may not read, nor more than three times a day for a course.
- Not in the app yet: reminders as notifications, with a tray icon and starting at login, if you
  turn on *Keep PageLamp in the tray and start it at login*. The app's screens for them are still
  turned off.

### Changed
- `pagelamp course remove` and `pagelamp course purge` now show what goes and ask before they change
  anything. Scripts need `--yes`: without a terminal, and without `--yes`, they change nothing.
  `--yes` skips the list and the question; `course remove --dry-run` only shows the list, as before.
- After its 7 days, a removed course's data can be deleted at any time, at the latest when PageLamp
  next starts or syncs (before, at the next sync).
- Removing a source keeps your weekly notes and plan drafts, which can name its courses, but a plan
  draft with a course of it that you had hidden or removed goes too.
- On Windows and Linux, opening PageLamp while it runs shows its window instead of starting it a
  second time, as on macOS.
- The *Read syllabi with AI* card on the *Courses* page has *Not now*, which hides it for two weeks.
- The diagnostic report also gives the version of Codex PageLamp pins and any it installed, says
  that the Claude plan isn't in this build, and counts PageLamp's AI runs of the last 13 months by
  outcome and the failed runs it keeps by kind (counts only, never model names, prompts or
  answers).
- In a Canvas course that hides its *Pages* list, the course's Home page can now be one of the
  *Materials to read dates from* (as *Course home page*), once PageLamp has read it. Before, only
  the *Pages* list could say which page that is. A Home page PageLamp couldn't read, or one that a
  module asks you to view and that it never read, can't.
- `pagelamp ai status` says "the note changed since you accepted it" for a provider whose note
  changed after you accepted it, instead of "not accepted yet".

### Fixed
- *Download files…* on a course: when a sync starts while its dialog is open, the dialog stays and
  says why *Download* waits. Before, the button was only turned off, and the reason was shown
  outside the dialog.
- After an update that reads calendar feeds differently, a feed read by the older version no
  longer keeps its old entries until its next sync: the next automatic sync reads it again right
  away, and with automatic sync off, *Sources* (and `pagelamp status`) asks you to sync it. A
  sync now reads calendar feeds before course folders and Canvas, and when a feed's entries of a
  course change, a card about the course's dates that waits for you is checked again (also one
  read by AI, without asking the model again). So a card no longer asks "This disagrees with the
  class times in your calendar" because of entries the older version read as classes.

### Upgrading from 0.3.0-alpha.3 or 0.3.0-alpha.2
- The first start of this version upgrades the database to format 5, for the done marks. It saves
  a copy as `pagelamp.db.v4.bak` next to it first. Only the newest copy is kept:
  `pagelamp.db.v3.bak`, which the update from v0.3.0-alpha.1 made, is deleted then. If you may want
  to go back to v0.3.0-alpha.1, copy that file somewhere else before you update. If the new copy
  can't be written, the upgrade still goes ahead, and `pagelamp doctor` and the diagnostic report
  say there is no backup. v0.3.0-alpha.3 and v0.3.0-alpha.2 can't open the new format: the app asks
  you to update, and the command line says so. Their MCP server can still read it, with every
  deadline open, but can't save a study plan.
- The note on what a model provider receives has changed with the new features. Each provider you
  turned on shows it once more and is used again only after you accept it: in *Settings → AI
  models*, or with `pagelamp ai use`. Until then a syllabus reading with that provider doesn't
  start.

## [0.3.0-alpha.3] — 2026-12-21

The third pre-release of v0.3.

### Added
- **Course dates from the syllabus.** On a course's *Timeline* tab, *Proposed dates* shows the first
  and last day of classes, the breaks, the exam period and the day of the final exam found in the
  course's syllabus, schedule and announcements, each with the words it comes from. Nothing changes
  until you press *Accept*; *Edit…* changes the dates first, and *Dismiss* drops them. PageLamp
  checks every date against the materials, leaves out what it can't find there, and lists what the
  outline doesn't show in plain words (a year, say, or which week number follows a break). When two
  materials give different dates, it asks you which one is right, and marks the one that your dates
  have now. When there are two days for the final exam, neither is chosen beforehand. If you accept
  dates with open points, the weeks count as an estimate until you save the dates yourself. When the
  syllabus changes later and words that a date came from are gone, the tab says so.
- PageLamp looks through these materials for dates after each sync of a course folder or a Canvas
  source, also an automatic one, and when you press *Find dates without AI*. This happens on your
  computer, without AI, and sends nothing. It only proposes: English, French, German and Chinese
  outlines are read, but in many it finds no dates, or not all. When an announcement later moves a
  date, gives a day for the final exam or says that there is none, a new card asks about it, once.
- *Read the syllabus with AI* on the *Timeline* tab has a model you set up read the dates. It
  understands more outlines than the look without AI. Before you start, the app shows an estimate of
  what a reading can cost at most; a call that has to be made again can add to it, and a model
  PageLamp has no price for gets none. *Stop* ends a reading. Dates read by AI are labelled
  *AI-generated*, with the provider, the model and the day. AI can be wrong: compare the dates with
  your outline.
- *Materials to read dates from* on the same tab lists what is read, before anything is. You can
  leave materials out or add others. A file that isn't on your computer yet is downloaded only when
  you press *Download (counts as viewing in Canvas)*.
- *Read syllabi with AI* on the *Courses* page reads several courses, one after another: current and
  upcoming ones that have no dates you confirmed. At the end it lists each course's dates, and you
  tick the ones that match the outline. A course whose outline doesn't show all its dates can't be
  ticked: open it and look.
- *Settings → AI models*: add an API key (OpenAI, Anthropic, Google Gemini, OpenRouter, or another
  service with an OpenAI-compatible address) or use Ollama or LM Studio on your computer. Before
  PageLamp uses a service, it shows what that service receives, whether it trains on it, how long it
  keeps it and who pays, and you turn it on yourself. There you also choose the model, test it, and
  set a monthly budget. The provider bills what you use; a model on your computer is free. *Settings
  → AI usage* shows the runs, tokens and estimated cost of each month. *Remove all AI data* deletes
  keys, settings, usage and what AI wrote, but keeps course dates you accepted. Keys are kept in the
  system keychain (see [PRIVACY.md](PRIVACY.md)).
- *Sharing materials with AI services* on a course's *AI policy* tab records whether the course's
  materials may be shared. A model in the cloud gets them only after you answer *Yes, it's allowed*,
  and PageLamp asks before the first such reading. No model reads a course that is hidden, marked
  "No AI" or has AI access off. Your own AI app isn't affected by the answer.
- *Course dates* on the *Timeline* tab also has the breaks (with or without a week number of their
  own), the end of exams, the day of the final exam, a second part for full-year courses, and a
  first week that is Week 0.
- `pagelamp course calendar <course>` does the same on the command line: `--scan` looks without AI,
  `--read` reads with AI, `--accept` (with `--final-exam <day>` where there are two days),
  `--dismiss` and `--confirm` decide. Without an option it lists the dates, the proposals and the
  materials a reading would use, and sends nothing. `pagelamp course term` changes nothing for a
  course that has such dates, and says so.
- While dates that AI read wait for your answer, a sync keeps the course even if its folder is
  missing: they are still there when the folder is back.

### Changed
- A table in a Word file or on a course page is stored with a line for each row, so that the search,
  the notes and your AI app see which words belong together. What PageLamp has already read is read
  again once. For a course page this takes a request to Canvas, so it happens only for pages that a
  course's dates are read from (at most four a course), and only in a sync that you start or that
  runs while you use the app.
- `pagelamp course sharing`: only `allowed` lets a model in the cloud have a course's materials.
  `not-sure`, or no answer, holds them back like `not-allowed`.
- The monthly budget, set with `pagelamp ai budget` before, now counts real runs, also ones that
  failed, were stopped or were cut off, for what the provider may bill; with OpenRouter, for what it
  says it charged if that is more. PageLamp tries a failed call again only if the budget has room
  for it.
- `pagelamp ai remove --all` also deletes the usage history and what AI wrote, and then clears the
  deleted text out of the database file.
- *Also use these dates in* gives the other courses the breaks, the week numbers and the end of
  exams too.
- PageLamp waits with installing an update until a syllabus reading is done.

### Fixed
- Quizzes, exams and work that is due in a calendar feed or in a Canvas course's calendar are told
  from classes by their titles, now in French, German, Spanish and Chinese too ("Essay 2 deadline",
  "Partiel 1", "Klausur", "期末考试"); an assignment in Canvas's own feed always counts, even one
  called "Lab 3". What is about an exam stays a class ("Midterm review", "Exam week", "No quiz this
  week"), and so does a lecture whose description mentions next week's homework. Up to
  v0.3.0-alpha.2, feeds took these for deadlines and knew only English words, and an exam that was
  only in a Canvas course's calendar was a class. Where a title can be read both ways, it counts as
  the exam. The next sync corrects the entries you already have.
- When you copy a course's dates to others of its session, dates that start later than the term,
  because you joined the course late or it begins later, stay in that course.

### Security
- The library that unpacks the Codex runtime is updated for a published advisory
  (RUSTSEC-2026-0344: a crafted file could make it use too much memory). PageLamp checks the
  download against its known checksum before unpacking it, so earlier versions were not open to
  this in practice.

### Upgrading from 0.3.0-alpha.2
- The database keeps its format (4), so no copy is made and the one from your last update stays.
  v0.3.0-alpha.2 can open it too, but knows only the first day of classes and the end of exams of
  the dates you accepted here, not the breaks. From an older version, see "Upgrading from
  0.3.0-alpha.1" below.

## [0.3.0-alpha.2] — 2026-12-20

The second pre-release of v0.3.

### Added
- Removing a course (*Remove from PageLamp…* on the course's *Settings* tab, or `pagelamp course
  remove`): it leaves every list and your AI app at once and stops syncing. *Review past courses…*
  next to *Past courses* removes several at once, and when courses look finished, a notice on the
  *Courses* page suggests it. For 7 days (not with *Delete now instead of in 7 days*, `--now`)
  *Undo* in *Settings → Removed courses* (or `pagelamp course restore <id>`) brings it back; after
  that the course's data is deleted at the next sync (or at once with *Delete now* there, or
  `pagelamp course purge <id>`), and the course's download folder goes to the Trash, with any files
  you put there yourself, unless you tick *Keep downloaded files* (`--keep-files`; it then stays in
  the data folder, under a name ending in `(kept)`, and no sync, restore or source removal touches
  it). If the pre-update backup was made while the course was in PageLamp, it still holds the
  course's text. *Also delete the pre-update backup* (`--delete-backup`) deletes it with the
  course's data. The backup is a copy of your whole database, and you need it to go back to the
  older version. Once it is 14 days old, the box is ticked already: untick it to keep the backup. A
  small record of the course (its name, code and your settings for it) stays so that a sync doesn't
  add it back (see [PRIVACY.md](PRIVACY.md)). But if you rename the folder of a course you removed
  from your course folder, the next sync adds it as a new course, without your settings. *Removed
  courses* lists them; so does `pagelamp course removed`, with the ids these commands need.
  After a course's data is deleted, *Restore* (`pagelamp course restore <id>`) can bring it back by
  syncing it again, with your saved settings; its files come back as not downloaded (not if Canvas
  no longer lists it or restricts access to it, or while Canvas can't be reached). A plain sync
  leaves a removed course out; after *Forget* (`pagelamp course forget <id>`), the next sync adds it
  back, without your saved settings, if its source still lists it. While a course comes back, "No
  AI", AI access off and hidden hold from the start, and your AI app finds none of its text before
  it is back.
- Courses of one school session count the same weeks. This item and the next work only at the one
  school whose session codes PageLamp reads, and only between courses of the same campus and the
  same part of the year (a full-year course and a one-term course don't share weeks). A course
  without dates of its own, whose term the school calendar (below) has no dates for (so far Summer
  2027 and years other than 2026-27), takes week 1, and the last day of classes where that course
  states one, from another course of its session (the dates you set there, its own dates that its
  materials bear out, or the week its module unlocks pin down), unless its own week-numbered
  materials clearly put week 1 elsewhere, and says which course they come from. When the courses
  that would lend disagree (dates you set come before a course's own dates, and those before module
  unlocks), none of them lends its dates, and each says so. A course whose weeks come from its own
  dates or the school calendar keeps them, and says when a course of its session puts week 1
  elsewhere; to use one course's dates in the others, copy them (see the next item).
- *Also use these dates in*, under *Course dates* on a course's *Timeline* tab, makes the dates you
  save for one course the dates of other courses of its session, with *Undo*. Courses without dates
  you set come ticked, even when their weeks come from Canvas, their folder or the school calendar;
  a course with dates you set says they would be replaced. On the command line: `pagelamp course
  copy-dates <from> [<to>…]` (or `--same-session` for all of them, hidden ones too). It replaces
  dates you set in those courses without asking, and it has no undo. Without courses to copy to, it
  only lists them, and says which have dates you set.
- The school calendar file has the 2026-27 Fall and Winter dates (first and last day of classes,
  reading week, exam period) of the school whose session codes PageLamp reads; its courses without
  usable dates of their own count their weeks from them. Dates of your own, of Canvas or of a folder
  keep their start and end and take the reading weeks from it, with three exceptions: a first day in
  a break counts from the next class; a last day at the end of the first half of a full-year course
  doesn't end the course, unless you set both days yourself; and a last day from Canvas or a folder
  that lies more than four weeks after the session (for a full-year course, also one more than four
  weeks before its end) is replaced by the school's last day of classes. A course with only a start
  also takes the last day of classes and the exam period. For a course in a course folder, this and
  the two items above work only if its `course.toml` has the line `institution = "uoft"` and its
  code or name has the full course code and ends in the session code (a folder called `DEM332H5 F
  20269`, for example).
- The weeks follow your professor's numbering: when the materials after a reading week, or in
  the second half of a full-year course, number the weeks another way than the school calendar's
  count, the count changes with them, and the *Timeline* tab says so. The same holds for a course
  whose first day you set later than the term's. Until enough of them agree, and where the same
  materials may just as well be a week early or late, the week shows at most medium confidence.
- `pagelamp ai`: add model providers (with an API key, or a model server on this computer), list
  their models, test one, choose the model each AI feature would use, and set a monthly budget.
  `pagelamp course sharing` records whether a course's materials may be shared with AI
  services. No feature uses a model yet, and the app's screens for it come later. Keys are kept
  in the system keychain (see [PRIVACY.md](PRIVACY.md)).
- `pagelamp doctor` and the diagnostic report also list the kinds of model provider you added,
  whether their keys are in the keychain (never the keys), and whether model servers on this
  computer answer; and, when there are any, how many courses have a Canvas term that looks like
  an enrollment window (so it isn't used to count weeks) and how many removed courses are still
  waiting for their purge or for their files to go to the Trash (counts only, never names).

### Changed
- Dialogs, menus and popovers are see-through glass on macOS and on Windows 11 (22H2 or later). They
  stay solid on Linux, Windows 10 and the first Windows 11 (21H2), with *Reduce transparency*
  (*Settings → Appearance*, or your system's own setting) and with increased contrast.
- **Removing a Canvas source moves its courses' download folders to the system Trash.** v0.1.0 and
  v0.3.0-alpha.1 delete these folders for good, with everything in them: the files PageLamp
  downloaded, copies you annotated, and any files you put there yourself. If you still use one of
  those versions, copy what you want to keep somewhere else before you remove a source. Now nothing
  in them is deleted for good: a folder the Trash refuses stays in the data folder, under a name
  ending in `(kept)`, and PageLamp never touches it again, also if you add the source again. If it
  can't be renamed either (a file in it is open, say), it stays under its own name, and adding the
  source again uses it again. The app says before you confirm that your own files go along, and how
  many files there are; afterwards the app and `pagelamp sources remove` say where each folder is.
  A folder stays as it is if it is a link, or as long as a course of another source uses it. If
  Windows asks whether to delete a folder for good because the Recycle Bin can't hold it, answer
  *No*: PageLamp then keeps it.
- A source whose token or feed link can't be deleted from the keychain, or whose removal can't
  delete the pre-update backup, is removed all the same, and the app and `pagelamp sources remove`
  say what is left. Before, they reported that the removal had failed.
- A course that ends with a term of the school calendar isn't *Ended*, or suggested for removal,
  during the exams or in the 21 days after them, unless Canvas says it is over. After the exams
  it is *Finishing* and says at least until when. The end of a Canvas term that isn't used to
  count weeks is a sign that a course is over only 21 days later, not the day after it.
- The status text of a *Finishing* course no longer says that exams or other events are still to
  come, and it keeps the day classes ended as its start. After its last date, a course that is
  *Finishing*, or that you keep as current, is called that and not *Ended*. Where no exam dates are
  used, the *Timeline* tab says that the end of the exam period is an estimate.
- *Dates used* on the *Timeline* tab marks the dates that come from the university's calendar when
  the others come from Canvas, a folder or you, and shows your last day of classes when it is the
  only date.
- When your materials stay two or more weeks off the dates you set, the week shows medium
  confidence, not high.
- A file without a week number that was posted in a reading week is listed with the week before it.
- A Word or PowerPoint file whose contents are larger than it says is refused as damaged. Small
  ones were still read before.

### Fixed
- **A Canvas sync no longer deletes or overwrites your files in the download folder** (`files/` in
  PageLamp's data folder). In v0.1.0 and v0.3.0-alpha.1, a full sync, in v0.3.0-alpha.1 also one
  that started by itself, deleted for good every file directly in a course's folder there that
  PageLamp didn't know: your own notes, a copy you had annotated and saved under another name, and
  the downloaded copy of a file that Canvas no longer listed (deleted, hidden, or replaced by a new
  upload). When a file kept its place in Canvas, downloading a new version overwrote what you had
  written in the copy. PageLamp can't bring those files back; a backup of your computer may have
  them. If you still use one of those versions, keep your own files somewhere else. Now:
  - A sync deletes no file there for good. The copy of a file that Canvas no longer lists stays on
    your computer; PageLamp no longer lists it or uses its text. (The text it already has stays in
    use while Canvas still names the file, for example a locked one; if PageLamp knows the file
    only from a link; and if the course's Files list is hidden or couldn't be read, because
    PageLamp then can't tell that the file is gone.)
  - When a file you downloaded has a new version, also one the instructor uploaded in its place,
    PageLamp moves the old copy to the system Trash if nobody changed it since the download.
    Otherwise your copy stays beside the new one, if need be under a name like "501-slides (my
    copy).pdf", and the sync tells you. (A file uploaded in place of another is recognized only
    when the course's Files list can be read.) On macOS and Linux, tags, comments and notes that a
    program attaches to the file itself (in its extended attributes, as some PDF readers do) count
    as changes too; notes it keeps somewhere else don't. PageLamp can't tell for files an earlier
    version downloaded, so it keeps those as well.
  - What you wrote in a copy isn't taken for the course's text when the same file is downloaded
    again. If only its date changed in Canvas, your copy stays as it is. If PageLamp needs a clean
    copy to read (the file was renamed, or gone from Canvas for a while, or you moved PageLamp's
    data folder), it keeps yours beside it, as above.
- **Your settings for a course no longer go when its folder is renamed, moved or missing.** In
  v0.1.0 and v0.3.0-alpha.1, the next sync (in v0.3.0-alpha.1 also one that started by itself)
  deleted a course of your course folder, with everything you had set for it, when the course's
  own folder was renamed (even if only upper and lower case changed), moved, replaced by a link or
  away for a while. It deleted all of them at once when the course folder was empty, for example
  because its disk wasn't connected. When the folder was back, the course started again with the
  defaults: your AI app could read a course you had marked "No AI" or switched off. PageLamp can't
  bring those settings back, so check the AI policy, the AI access, the dates and the hidden
  courses if you use a course folder. Now:
  - A course for which you set anything stays, without its materials, as "Folder not found" among
    the past courses, or among the current ones while you keep it there with "I'm still taking
    this". When its folder is back, everything is as it was. If you don't want the course any more,
    remove it (see *Removing a course* above). A course for which you set nothing still goes with
    its folder, unless it alone held files that your AI app may not read (below).
  - If there is no course in the course folder at all, nothing is deleted, and the sync says so.
    Nor is any course when an entry there can't be read.
  - A course keeps its settings under a new name if it is clear which course it is: one folder is
    gone, one is new, and the two have a course code that no other course has, or mostly the same
    files. The sync tells you. Otherwise PageLamp doesn't guess. A change of upper and lower case,
    or of the way an accented letter is stored, is no new name.
  - If files of a course that your AI app may not read ("No AI", AI access off, hidden, or removed,
    until its data is deleted) move to another folder, for example because you moved the course into
    "Archive", AI access is off for the course they are in now, before any of their text can be
    read. The sync tells you, and as long as it is off for this reason the course's AI access
    setting and `pagelamp courses` say why. You can turn it on, and it stays on, also when more
    files of the same course follow.
  - In a new folder a copy of such a file is enough for this. In a course you already had, a copy
    closes nothing as long as the other course still has the file or, for a copy an earlier sync
    already found, has a changed version in its place: it can be a handout of both.
  - The sync says when it doesn't read a course because there is only a link to its folder.
  - What a sync says about a source stays on *Sources & sync*, while the app is open, until you hide
    it or that source has synced again, also when PageLamp started the sync by itself and another
    source failed.
- **Your AI app gets deadlines in your local time.** In v0.1.0 and v0.3.0-alpha.1, PageLamp gave
  your AI app every time in UTC and didn't say where you are, so it could name the wrong day: work
  due on 29 September at 23:59 in Toronto was passed on as 03:59 on the 30th, and something early
  in the morning in Asia or the Pacific as the day before. Every time your AI app gets (deadlines,
  classes, announcements, materials, the last sync) is now in your computer's time zone, with its
  difference from UTC, and your AI app is told today's date and weekday. PageLamp's own screens
  already showed your local time.
- An all-day event of your Canvas calendar, such as a holiday, keeps its date when your computer is
  in another time zone than the course, and stays in the list of coming dates until its day is over.
  In v0.1.0 and v0.3.0-alpha.1 it could show as the evening before, and left the list as soon as its
  day began. This takes effect with the next sync. After you change time zone, sync once so that
  all-day events keep their date.
- **The clock is right again in British Columbia, Alberta and Manitoba.** These provinces didn't
  set their clocks back on 1 November 2026, but v0.1.0 and v0.3.0-alpha.1 count as if they had.
  Since that day an entry of a calendar feed that names one of their time zones (such as
  `America/Vancouver`) shows an hour late; and in v0.3.0-alpha.1, between midnight and 1:00, the
  day before counts as today, and a post from that hour as posted the day before. The same goes
  for the Northwest Territories and Cuba. In Morocco it is the other way round since 20 September
  2026: such an entry shows an hour early, and between 23:00 and midnight the next day counts as
  today. PageLamp now goes by your computer's own time zone rules on macOS and Linux, and by
  current ones on Windows. Entries it already has are corrected by the next sync.
- **Your AI app no longer gets a hidden course's tasks from your study plan.** In v0.1.0 and
  v0.3.0-alpha.1 a hidden course left its course list, search and deadlines, but not the study plan
  your AI app had saved: it went on getting the titles and descriptions of the course's tasks. They
  are left out now, also when the plan names the course by its code or name; the same goes for a
  removed course. (PageLamp can't tell for a task that names no course, or names it in a way
  PageLamp doesn't recognise, such as only a part of a long name.) The app still shows you a
  hidden course's tasks, and when your AI app saves a new version of the plan, the tasks it can't
  see stay in it, from the new plan's first day on. When you remove a source, the tasks of its
  hidden and removed courses go too. A task that could be for a hidden or removed course or for one
  you can see isn't given to your AI app either, but the app shows it and never deletes it. In rare
  cases a task for a course you can see is taken for one of a removed course with nearly the same
  code or name, and is hidden and deleted with it. Tasks that have PageLamp's own id for the course
  aren't affected.
- **Removing a source also clears its text out of the database file.** In v0.1.0 and
  v0.3.0-alpha.1 neither PageLamp nor your AI app could read it any more, but the text of its
  materials, the names of its courses and the name of your Canvas account could stay in
  `pagelamp.db` until PageLamp needed the space. PageLamp now rewrites the file without it, which
  can take a while if you have many materials, and needs free disk space of up to twice the file's
  size for a moment; if it can't now, the next sync tries again. What those versions left there goes
  when you next remove a source, or when a removed course's data is deleted. Saved study plans
  stay, with their tasks for courses you could see.
- A list of coming deadlines goes to the end of its last day. In v0.1.0 and v0.3.0-alpha.1 it
  stopped at the current time on that day, so your AI app, asked in the morning what is due
  tomorrow, could miss work due tomorrow at 23:59.
- If the computer goes offline while the app is open, the app no longer waits for the internet to
  save or show what is on this computer. In v0.1.0 and v0.3.0-alpha.1, what you changed for a
  course (its dates, its AI-use policy, whether it is hidden) and other settings were only saved
  once the computer was online again, and not at all if you quit the app before that; a page you
  hadn't opened yet kept loading.
- With an HTTP proxy set on your computer, PageLamp asks a calendar feed or a Canvas that runs on
  the computer itself directly. Their secret address or token used to go to the proxy without
  encryption, unless the proxy was set to leave this computer out. Feeds and Canvas sites on the
  internet aren't affected. A model server on this computer (`pagelamp ai`) is reached directly too.
- `pagelamp course term <course> --end <date>` keeps the start date you set before, and `--start`
  the end date; it prints both, and asks you to check a date from 0.1 that it kept.
  `pagelamp course policy <course> <policy>` without `--note` keeps the note; `--note ""` clears it.
  Both used to clear what you left out.
- If you stop a sync while it reads a file it has just downloaded, the next full sync reads that
  file, without downloading it again. A new file used to count as not downloaded then, and a new
  version of a file kept the old text.
- If you stop a course's file download, the app says so. It used to say that there were no new
  files.
- If you quit PageLamp while *What's new* is open, it shows it again at the next start.
  v0.3.0-alpha.1 didn't, and after an update from v0.1.0 it then never looked for a new version by
  itself, although *Settings → Updates* said so (*Check now* worked). If that happened to you, this
  version shows all of *What's new* once more. Someone new who quits during the first steps no
  longer gets *What's new* at the next start.

### Security
- Libraries with published security advisories are updated, among them the bundled SQLite, the
  ZIP reader, the JSON parser and certificate checking.

### Upgrading from 0.3.0-alpha.1
- The first start of this version upgrades the database to format 4. It saves a copy as
  `pagelamp.db.v3.bak` next to it first. Only the newest copy is kept: `pagelamp.db.v2.bak`, which
  the update from v0.1.0 made, is deleted then. If you may want to go back to v0.1.0, copy that file
  somewhere else before you update. If the new copy can't be written, the upgrade still goes ahead,
  and `pagelamp doctor` and the diagnostic report say there is no backup. v0.3.0-alpha.1 can't open
  the new format (its MCP server can still read it, but can't save a study plan).

## [0.3.0-alpha.1] — 2026-10-18

The first pre-release of v0.3.

### Added
- Automatic updates: while it is open, PageLamp looks for a new version on GitHub once a day and
  shows a notice when there is one. It always asks before installing (*Install and restart*), and
  it installs only an update whose signature it has checked. An update isn't installed while a
  sync is running. The check sends nothing about your courses; GitHub sees your IP address and
  your PageLamp version, as with any download (see [PRIVACY.md](PRIVACY.md)). A copy installed
  from the `.deb` or `.rpm` gets a link to the new version's release page instead.
- *Settings → Updates*: the version you run, a switch for the daily check, *Check now*, and the
  update channel (Stable or Beta; a pre-release like this one starts on Beta). The first-run
  setup (or, after an upgrade, *What's new*) explains the check and has the same switch;
  PageLamp doesn't check on its own before you have seen it.
- Automatic sync: while the PageLamp app is running it syncs by itself, twice a day unless you
  choose once a day or off (in the app, or `pagelamp sync --auto <off|daily|twice-daily>`). It
  never downloads files. With nobody at the app it checks your token and asks Canvas only for
  your course list (with each course's syllabus), deadlines and announcements; modules, pages,
  the file list and assignments are read when you start a sync, or when you open PageLamp, or
  come back to its window and click or type there (scrolling doesn't count), and the last full sync is old enough
  (or a newly found course is waiting for its first full sync). Closing *What's new* or changing
  this setting counts as being at the app too. Canvas may record such a full sync as your
  activity in each course, as when you press Sync. A course found in between is listed at once
  and says that its materials haven't been read yet. After you stop a sync, nothing starts by
  itself for an hour. A sync PageLamp starts by itself says so in the `User-Agent` it sends to
  Canvas, and in the log, with the kind of input that showed you were at the app (never which
  key).
- Course weeks that follow the real teaching dates: a Canvas term that is really an enrollment
  window (for example a "Fall" term that runs from May to January) is no longer used to count
  weeks. PageLamp uses the dates you set first; then the Canvas course's own dates or the Canvas
  term (for a course folder, the folder's dates), when they fit a teaching term; and otherwise the
  week numbers in the materials your instructor posts. Each course shows whether it hasn't
  started, which teaching week it is in, or that it is in exams or has ended.
- "Where this course is" on a course's **Timeline** tab: the week or phase and how sure PageLamp
  is, the dates it used and where they come from, the dates it didn't use and why, and the
  course's status.
- Past courses: finished courses, and courses that have no dates and nothing new for about four
  months, move to a collapsed "Past courses" group in the app ("Past" in `pagelamp courses`),
  and courses that haven't started are listed under "Upcoming". Past courses keep their
  deadlines in the list; "I'm still taking this" moves a course back.
- Canvas: PageLamp reads the page a course's Home shows, and the pages of the same course that
  the Home page, the syllabus, other pages and announcements link to (one step, within limits).
  Files they link to are listed, not downloaded. This is how notes and files are found in a
  course that hides its Pages or Files list; PageLamp still never asks for either of these lists
  when the course hides it. (It asks for a course's modules, assignments and announcements
  whatever the course menu shows, as v0.1 did.) A page that no list of the course gives a change
  date for is read again by every sync you start, and by an automatic sync at most once a day;
  Canvas may record each read as a view.
- What PageLamp didn't read of a Canvas course is recorded with a reason. `pagelamp sync` prints
  a line per course with what it found through links and how many things it couldn't read; your
  AI app gets the list with the reasons and is told not to guess at it.
- In the app, after a sync the row of a Canvas source has a line for each course that doesn't
  show its Pages or Files list in Canvas, or where pages and files were found through links;
  the course's page says in its header which lists aren't shown.
- In the app, a Canvas course's page lists what PageLamp didn't read of the course and why
  ("What PageLamp didn't read", at the end of This week): what waits for you, what couldn't be
  read last time, what PageLamp can't read, and what it never reads. When a sync left something
  unread that went wrong or waits for you, the course's line on the sync row leads there.
- MCP: a new read-only tool, `list_materials`, lists every material of a course, 50 at a time.
- Stop a running sync or file download: *Stop* in the sync capsule's details, in *Sources & sync*
  and in the first-sync step. It stops at the next file, course or download; what was synced so
  far is kept, and the source isn't marked as failed. A sync started from the command line can't
  be stopped from the app.
- Files are read in a separate, resource-limited process, so one bad PDF can't stop a sync; the
  diagnostic report counts the files that can't be read, by reason. *Settings → Help & feedback*
  shows the same counts and says when this file reader can't start.
- A backup of the database before an update changes its format: `pagelamp.db.v2.bak`, next to
  the database. Only the newest backup is kept, and it is deleted when you remove your last
  source.
- When your data was saved by a newer PageLamp, the start screen says so and offers *Check for
  updates*; your data isn't changed.
- A new look for the desktop app: course pages read like paper with thin dividers, the toolbar
  turns to glass as you scroll, sync status sits in a small capsule, and a warm band marks this
  week. On Windows 11 22H2 and later the window uses Mica; "Reduce transparency" in Settings
  makes every surface solid, and on Linux "Increase contrast" gives darker text and borders. On
  Windows and Linux the typeface is now Inter; macOS uses the system font.
- Command line: `pagelamp course timeline <course>` prints where a course is, with the dates used
  and not used and why. `pagelamp course keep <course>` is "I'm still taking this" (`--until
  <date>`, or `--clear` to undo). `pagelamp courses -v` lists the reasons under each course.
  `pagelamp status` shows the automatic sync setting. `pagelamp doctor` gains lines for the file
  reader, the files that can't be read and the last database update, and the diagnostic report
  lists the result of the last update check (time, channel and a result code; no addresses).
- Releases: GitHub attests every file listed in `SHA256SUMS`; check one with
  `gh attestation verify <file> --repo Euswbnix/pagelamp` (see [SECURITY.md](SECURITY.md)).
- Releases: every installer and command-line archive carries `THIRD-PARTY-NOTICES.txt`, the
  licences of the software and data from other projects that PageLamp contains.

### Changed
- Canvas: a page that a module asks you to view is no longer read until you have viewed it in
  Canvas; as far as we can tell, reading it for you could mark it as viewed. Such pages are
  listed as not read. In two cases PageLamp can't know beforehand: when it reads a course's Home
  page for the first time, or again after the course got another Home page; and when a link uses
  another address of such a page. If it opened one, the sync says so.
- Canvas: a sync asks for a course's announcements of the last 365 days (was 120). Older ones
  PageLamp already has are kept, as before.
- A Canvas sync of only some courses (`pagelamp sync --course`, or downloading one course's
  files) no longer counts as a sync of the whole source: "Last synced", `pagelamp status` (now
  "Last full sync") and `sync_status` keep the time of the last full sync.
- Canvas: the request that lists your courses also asks whether each course is concluded, and
  PageLamp keeps each course's time zone and the dates Canvas reports for it.
- On a Canvas site whose session codes PageLamp knows how to read (one site so far), it takes the
  session code at the end of a course's code or name (for example 20269) as a rough range of
  months for the course. The range is only a bound: it limits which dates are accepted, and it
  helps tell a course that hasn't started from one that is long over. It never counts weeks, and
  on its own it never marks a course as ended.
- The dates form on a course's **Timeline** tab is now "Course dates": the first and last day of
  classes, filled in with the dates PageLamp is using. The three weeks after the last day count
  as the exam period, and your dates come before every other source.
- In the exam period a course has no teaching week: its **This week** tab and the MCP tool
  `week_materials` show the materials of the last 14 days and say why.
- A course file whose text can't be read now says why, in the app's language: no text found (for
  example a scanned PDF), too large, password-protected, damaged or an old format, or it hit the
  file reader's time or memory limit; the week's count of files your AI app can read leaves them
  out.
- Sync steps are shown in the app's language. A source's raw error text and its sync warnings sit
  behind "Technical details", which you can copy.
- In the app, a Canvas file you can still download is labelled "Not downloaded yet" (was "Not
  downloaded"); locked and too-large files keep their own labels.
- MCP: tools declare all four annotation hints (read-only, destructive, idempotent, open-world).
- MCP: `course_overview` and `week_materials` report `course.term_start`/`term_end` as the dates
  that count weeks (the first and last day of classes), or null when none are known — never an
  enrollment-window term — with the new `course.term_dates_source`. `week_materials` gains
  `phase`; `course_overview` gains `lifecycle`, and its timeline gains `phase`, `default_week`,
  the teaching dates (`teaching`) and their source (`anchor`, plus `anchor_origin` when the dates
  are yours; `calendar_status` is always `none` in this version). `list_courses` gains `phase`,
  `lifecycle` and `outside_term`; ended courses stay listed.
- MCP: `sync_status` says whether PageLamp syncs by itself (`auto_sync`,
  `last_automatic_sync_at`), gives each source a `state` (fresh, old, never synced, failed, or
  needs the student, or `materials_old` when only its deadlines and announcements are current)
  and, when it is later than the last full sync, when those were read (`deadlines_synced_at`;
  `list_courses` gives it for each course too). `course_overview`, `week_materials`,
  `list_materials` and `read_material` carry a "data as of" line; `list_courses`,
  `course_overview`, `week_materials` and `list_materials` say when a course's modules and
  materials haven't been read yet (`structure_pending`), and so does `search_materials` when a
  search in that one course finds nothing. The hints no longer suggest running `pagelamp sync`:
  an AI app must not sync for the student.
- MCP: `course_overview` names the course's Home page and syllabus (`home`, `syllabus`), counts
  its announcements and lists what PageLamp didn't read (`not_readable`, with reasons).
  `get_announcements` takes an `offset` and says which announcements it shows of how many.
  `read_material` says when a file isn't downloaded, and why; in `course_overview` and
  `week_materials` a file that can't be downloaded carries `download_blocked`.
- `pagelamp courses` groups courses into Current, Upcoming and Past; past courses (also in
  `--json`) are listed with `--past` or `--all`. `pagelamp course term` dates mean the first and
  last day of classes.
- Releases: one universal macOS disk image for Apple silicon and Intel; Windows ships only the
  per-user installer (no MSI). Each release also carries the files the updater uses
  (`latest.json` and signed update packages).
- Building from source needs Rust 1.90 or newer.

### Fixed
- A file that became locked or was moved, and hasn't been read again, no longer shows its old
  text anywhere: not in search and not to your AI app.
- A course that PageLamp lists as ended, inactive or not started no longer reports a current
  week. Without usable dates, the week number of the last material posted (even years ago)
  was shown as the current week in the app, `pagelamp courses` and to your AI app
  (`list_courses`, `course_overview`, `week_materials`); these now say "Ended", "Inactive" or
  "Starts …" instead. Asking for a week by its number still works, and "I'm still taking this"
  brings the week back. A course PageLamp can't place yet (no dates, but something happened
  in it recently) can still show a week from its latest week-numbered material, marked low
  confidence.
- Canvas dates are counted in the course's own time zone (v0.1 used UTC, so something posted
  late in the evening could count for the next day). "Today" comes from your computer's time
  zone setting, so the app and the `pagelamp mcp` your AI app starts agree on the week.
- In the app, a course, material or deadline title that contains template text such as
  `{{when}}` is shown as written; in v0.1 it could take the place of a date in the sentence
  around it.
- In the app's sidebar, "Synced … ago" keeps counting while PageLamp stays open, and an old sync
  no longer shows a check mark.
- On macOS, *Connect your AI app* no longer says that this build isn't notarized by Apple.
- Spinners fade instead of turning when your system asks for reduced motion, and long source
  names wrap instead of pushing the status off the card.

### Security
- Link addresses in Canvas pages, announcements and syllabuses can carry access parameters.
  PageLamp now removes them from the link addresses in the text it stores, whatever the text
  came from, and before it gives text out (search, your AI app). A link your instructor put in a
  module as an item of its own keeps its address as written; that address is cleaned when it is
  given to your AI app. Files you downloaded are not changed. Text stored earlier is cleaned the
  next time PageLamp, the `pagelamp` command or your AI app's connection opens your data.

### Upgrading from 0.1
- v0.1.0 doesn't update itself: download this version from the releases page and install it by
  hand. This version checks for updates itself (see *Added*).
- Quit your AI app before you install. Then open PageLamp once, and open your AI app again. An AI
  app that still runs the old `pagelamp` can't read the upgraded database and asks you to update
  PageLamp.
- Windows, if you installed v0.1.0 from the `.msi`: this version has no `.msi`. The `-setup.exe`
  is made to remove that installation first (Windows may ask for an administrator's permission)
  and installs for your account only, so `pagelamp.exe` is in another folder afterwards: copy
  the setup from *Connect your AI app* into your AI app again. Nobody has tried this path by
  hand yet.
- If your AI app starts a `pagelamp` you installed on its own (from an archive, or with
  `cargo`), replace that file with this version's too.
- The first start of this version (the app, the `pagelamp` command or your AI app's connection,
  whichever comes first) upgrades the database. It saves a copy as `pagelamp.db.v2.bak` next to
  it first; if the copy can't be written, the upgrade still goes ahead, and `pagelamp doctor`
  says whether a backup was made. v0.1.0 can't open the upgraded database.
- The same start cleans what v0.1 stored: it removes access parameters from the link addresses in
  the stored text, and it does that before it makes the backup copy; and it deletes the old text
  of files that became locked or were moved.
- Dates you set in v0.1 that match the synced term are cleared (they were the old form's
  prefill). The remaining ones are kept, and the course's Timeline tab asks you to check them
  once.
- The app shows *What's new* once. Automatic sync and the daily update check are on unless you
  turn them off there, and neither runs before you close it. When you close it, a full sync
  may start at once if your last one is 12 hours old or more.
- From this version on, a full sync reads more of each Canvas course than v0.1 did (the Home
  page and linked pages; see *Added*). In a course that hides its Files list, a page that hasn't
  changed is also read once more, to find the files it links to. Canvas may record these reads
  as views.
- Finished courses move to "Past courses", and the week shown for a course can change, because
  weeks are counted from other dates than in v0.1.

### Known limitations
- Reading weeks, other breaks and exam dates can't be set yet. After a break the week shown can
  run ahead, and the three weeks after the last day of classes count as the exam period.
- A past course that Canvas still lists keeps syncing, and a course can't be removed yet. To
  keep one away from your AI app, hide it (course → *Settings* → *Hide this course*).
- Automatic sync and the update check run only while the PageLamp app is open.
- Updating inside the app is new. Nobody has tried it by hand on Windows or with the Linux
  `.AppImage` yet, and nobody has installed the Linux packages and gone through a sync; they are
  built by the same automation as the other downloads. If an update fails, install the new
  version by hand from the releases page.
- Reading the Home page and linked pages can't be turned off: it is part of every full sync of a
  Canvas course. With automatic sync off, a full sync runs only when you start one.
- Keep the Beta update channel (the default) while you run a 0.3 pre-release: the Stable channel
  has no 0.3 release.
- Installer file names and the OS-level app version show `0.3.0` for every 0.3.0 pre-release;
  the real version is in *Settings → Updates*, *Settings → About* or `pagelamp --version`.
- As in 0.1: no reminders or notifications; Canvas access uses a personal token; the desktop app
  doesn't put `pagelamp` on your PATH on macOS and Windows; the Linux `.AppImage` can't serve
  your AI app (use the `.deb`/`.rpm`); Linux builds are not code-signed; older `.ppt`/`.doc`
  files and scanned PDFs aren't searchable; Windows and Linux builds are x86_64 only.

## [0.1.0] — 2026-09-28

First public release.

### Added
- Local course knowledge base (SQLite + full-text search) with text extraction for PDF, PowerPoint
  (.pptx), Word (.docx), Jupyter notebooks, Markdown, HTML, plain text and source code; citations point to page,
  slide, cell or section.
- Sources: course folder (one sub-folder per course, week folders, optional `course.toml`),
  calendar feed (iCal/webcal, e.g. Canvas Calendar Feed), and Canvas with a personal access token
  (read-only; personal use only; files downloaded only on request).
- "Which week is this course in" inference with confidence and evidence.
- MCP server (`pagelamp mcp`) with 9 read-only tools plus `save_study_plan` (saves only to your local database), and the
  `weekly_review`, `catch_up` and `study_plan` prompts, for Claude Desktop, ChatGPT desktop /
  Codex and Claude Code.
- Per-course AI policy and AI-access switch; material text is withheld for "No AI" courses.
- `pagelamp` CLI and the desktop app (onboarding, sources & sync, courses, course detail,
  "Connect your AI app", settings), in English and 简体中文, light and dark.
- Signed and notarized macOS builds: the app (`.dmg`) and the standalone `pagelamp` binary are
  signed with a Developer ID and notarized by Apple (the ticket is stapled to the `.dmg` and the
  app), so they open without the System Settings → Privacy & Security steps.
- Signed Windows builds: the installers (`-setup.exe` and `.msi`), the app with its `pagelamp.exe`,
  the uninstaller and the standalone `pagelamp.exe` are signed with Azure Artifact Signing and
  timestamped, so Windows shows a verified publisher instead of "Unknown publisher".

### Upgrading from an earlier build
- After installing a new version, quit your AI app completely and open it again so it starts the new
  `pagelamp` (on macOS, open PageLamp once first so macOS lets the new build run).

### Known limitations
- On Windows, SmartScreen may still warn about a new release until the signing certificate has
  built up reputation (see the README). Linux builds are not code-signed; check downloads against
  `SHA256SUMS`.
- Canvas can report a course's term much wider than its classes (University of Toronto's Fall term,
  for example, runs from May to January), so PageLamp may show the wrong week, such as "Week 22"
  in late September. Fix it in the course's **Timeline** tab (*Wrong week? Set this course's term
  dates*). v0.3 will work the week out from the syllabus, the schedule and the published notes.
- Courses from past terms keep syncing when their instructor never closed them in Canvas. Hide them
  (course → *Settings* → *Hide this course*): hidden courses stay hidden after each sync and are never
  shown to your AI app. Removing finished courses is planned for v0.3.
- No reminders/notifications yet (planned for v0.3).
- Canvas access uses a personal token until an institution-approved sign-in is available.
- On macOS and Windows the desktop app doesn't put `pagelamp` on your PATH (use the full path shown
  in *Connect your AI app*); the Linux `.AppImage` can't serve your AI app — use the `.deb`/`.rpm`.
- Older `.ppt`/`.doc` files and scanned PDFs (no text layer) are listed but not searchable.
- Windows and Linux builds are x86_64 only.
- Text extraction runs in the sync process. PDFs are checked for decompression bombs and their image
  data is never decoded, but page content is still parsed in memory and LZW-only streams aren't
  measured, so a very dense or deliberately crafted PDF can use a lot of memory (an isolated
  extraction worker is planned for v0.2).
- Installer file names and the OS-level app version show `0.1.0` for every 0.1.0 beta; the real
  version is in *Settings → About* or `pagelamp --version`.
