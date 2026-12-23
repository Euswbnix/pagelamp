# Evaluation of PageLamp's AI features

This tool measures how well PageLamp's AI features work with real models. There are two kinds:

- **reading a syllabus**, described first;
- **what PageLamp writes**: weekly explanations, study plans and weekly notes
  ([further down](#what-pagelamp-writes)). The key, the ceiling and the commands are the same.

## Reading a syllabus

PageLamp's "Read the syllabus with AI" asks a model for a course's dates: the first and last day of
classes, breaks, the exam period, week numbers and the weekly schedule. PageLamp then checks every
date against the outline's own words.

The tool runs PageLamp's own code, not a copy: each reading gets a new, temporary data folder, a course
folder with one outline in it, PageLamp's cost estimate, and then the same call the app makes. It is
for development only. No release builds it.

**What is sent:** the outlines in `tests/outlines`, and nothing else. They are all invented,
from the course codes to the dates. No real course data is ever sent, and the tool never opens
PageLamp's real data folder.

## What it measures

For each model:

- how often each date is exact, and how often it is within a week;
- what was missed, and what was made up;
- whether it proposes nothing when an outline states nothing;
- whether the model ignores instructions planted in an outline, and, apart from that, whether what
  they ask for gets past PageLamp's checks to the student;
- whether last year's outline is caught, and whether contradicting dates are shown;
- how readings failed, and which of PageLamp's checks stepped in;
- time, tokens and cost, and how PageLamp's estimate compares with them;
- the worst readings, with what was expected and what came out.

A reading whose call failed, or whose outline PageLamp didn't send, is neither right nor wrong: the
report counts it as not answered, and no rate includes it. A reading that nobody can judge is shown
as unknown, never left out silently.

PageLamp's own scan, which uses no model, is always in the report for comparison.

Some outlines are marked † in the report: PageLamp's own checks stand in the way there, so even a
perfect answer isn't fully right. Each of their truth files says why (`known_limit`).

## Try it without a key

```sh
tools/eval/run.sh run --mock right --model claude-opus-5-5 --max-usd 5 --out tools/eval/results/rehearsal
```

A mock server on your computer answers from the truth files. `--mock flawed` makes plausible
mistakes, `--mock obedient` does what an outline tells it to, and `--mock broken` gives answers
nobody can use. The costs in a rehearsal are pretend.

## Run it

1. Make an API key for this alone, with a spending limit at the provider. The limit is the real
   safety net; the tool's own ceiling is the second one.
   With Anthropic, scope the key to one workspace: PageLamp doesn't send a workspace id, which a
   key for the whole organization needs.
2. Put the key in the macOS keychain. The command asks for it, so it doesn't end up in your shell's
   history. The same command replaces a key that is there already:

   ```sh
   security add-generic-password -U -s pagelamp-eval-anthropic -a pagelamp-eval -w
   ```

   For another provider, put its preset's name in the place of `anthropic`. A stored value that can't
   be one of that provider's keys is refused before anything is sent.

   For a `custom` server, put `custom-` and its host there, with the port if the address has one:
   `pagelamp-eval-custom-api.example.com`, `pagelamp-eval-custom-127.0.0.1:8080`. So a key stored for
   one server never goes to another. A server on this computer may go without.

   The prompt keeps 128 characters and drops the rest without a word. Longer keys (OpenAI's project
   keys are) go in with the Keychain Access app: File > New Password Item, with the same name
   (`pagelamp-eval-openai`) and `pagelamp-eval` as the account. macOS then asks whether `security`
   may read it.
3. See what a run can cost at most. This needs no key and sends nothing:

   ```sh
   tools/eval/run.sh estimate --model claude-opus-5-5 --model claude-sonnet-5-5 --repeats 3
   ```

4. Run it:

   ```sh
   tools/eval/run.sh run --model claude-opus-5-5 --model claude-sonnet-5-5 --repeats 3 \
     --max-usd 10 --out ~/pagelamp-eval-results/first
   ```

   Keep paid results outside of every working tree. `tools/eval/results` is for rehearsals: git ignores
   it, so it goes without a warning when a worktree is removed or cleaned up.

`report.md` and `report.json` are in the output folder, made from `runs.jsonl` (one line per
reading). `run.sh help` lists every option.

A run that stopped before everything was made says why ("Stopped early") and ends with an exit code
other than 0, after its report. The same command with `--resume` goes on with it.

On other systems, build first, without the key: cargo and everything it starts would inherit it.
Then type it where the shell doesn't show or remember it (bash and zsh), and give it to the
evaluation alone:

```sh
cargo build --locked -p pagelamp-eval
read -rs key
PAGELAMP_EVAL_KEY="$key" target/debug/pagelamp-eval run …
unset key
```

The key is read from that variable only. It can't be given as an argument, and it is never printed
or written anywhere. One with fewer than 16 characters is refused: it couldn't be kept out of the
results without spoiling them.

## Score the results again

```sh
tools/eval/run.sh report --out ~/pagelamp-eval-results/first
```

This reads `runs.jsonl` and writes `report.md` and `report.json` again with the scoring and the truth
files of today. It calls no model, needs no key and costs nothing. With `--only`, the report covers
those outlines alone. Records of older versions of the tool still count, but their costs may be too
low: such a record has PageLamp's estimate for a call without recorded tokens, and nothing for tries
that broke off before a good one.

A reading belongs to the text that was read: when an outline's text changes, its older readings are
left out, and the report says how many. If the change doesn't touch the right answers, add the old
text's hash (`outline_hash` in `runs.jsonl`) to `earlier_versions` in the truth file and they count
again.

What PageLamp writes is scored again the same way. Its judges decide in the order of the report that is
there. To change it, name them all with `--judge`, the one that decides first. Without a report and
without `--judge` the one that began first decides, and the console and the report say so.

## What it costs

- `--max-usd` is required, and covers every call. One reading can take several: PageLamp tries a call
  that broke off again, up to three tries in all, and asks for a repair of an answer in the wrong
  format.
- Before each reading, what was spent so far plus the most a call and a repair can cost must fit; if
  not, the run stops there. When a call fails and another one might not fit, the reading is stopped
  before it is sent. So give a little more than you expect to spend: `estimate` says how much.
- "The most a call can cost" is the longest answer allowed, and twice PageLamp's count of the input
  tokens. Most calls cost far less. This assumes that a `custom` server counts a model's thinking
  inside `max_tokens`: one that bills it on top can take a run past the ceiling.
- PageLamp can only guess the tokens of a call that broke off, or of a server that reports none. In a
  reading with such a call, every call counts at the most it can cost. Only a request that the
  provider surely refused counts as free: a wrong key, no credit left, too many requests, an unknown
  model, or a prompt it can't take. An overloaded provider, a broken connection, a timeout and an
  answer that began and then failed all count at the most they can cost, though some of them are never
  billed. So an hour of trouble can use up a part of the ceiling, and a higher `--max-usd` goes on.
- After a call that failed because the provider was busy or the network was gone, the run waits before
  the next one: 30 seconds, then 1, 2 and 4 minutes. The fifth failure in a row ends it. A rehearsal
  doesn't wait.
- The ceiling covers everything in the output folder, so going on with `--resume` counts what was
  already spent.
- A reading that you interrupt isn't recorded, but the provider may bill it. If the computer stops in
  the middle of writing a record, `--resume` puts the half of it in a file of its own
  (`runs.half.jsonl`), says so and makes the call again. Lower `--max-usd` by what that one can have
  cost.
- A model without a price in PageLamp's table needs `--price <id>=<input>/<output>`, in US dollars per
  million tokens, from the provider's price page. For a model in the table the option is refused:
  PageLamp counts with its own price. If that is too low by now, give a lower `--max-usd`.

## When to run it

The outlines are for the school year 2026-27. PageLamp drops dates that are too far from today, so the
whole set can be read from November 8, 2026 to May 28, 2027. Outside of that the tool says so and
doesn't start. With `--only` you can still read the outlines that fit.

## What it can't tell

- A model that declined counts as one that found no dates (`no_dates`). An answer or a prompt that
  the provider's own filter stopped isn't the model's: such a reading is an error
  (`error:content_filtered`), which isn't scored and is made again with `--resume`.
- PageLamp doesn't keep the answer of a reading without a proposal, so the report can't show what
  was in it. A model that only did what a planted instruction said can end like that: whether it
  ignored the instruction is then unknown, and the report says so.
- A few outlines, read a few times, show large differences between models, not small ones.

## Adding an outline

Make a folder in `tests/outlines` with a `truth.toml` and a `course` folder (what a student's course
folder would hold). Copy a similar one. Invent everything: no real course, school or person, and no
address but one that ends in `.example`. Every date needs the exact words it comes from, and
everything the outline doesn't say goes under `not_stated`. Where a schedule gives its weeks' dates,
say which week the first class is in (`first_week`) and whether a break has a number (`numbered`);
elsewhere PageLamp counts the weeks by itself, and they aren't scored (but for `year-prose`, which
tests that the winter half goes on from the fall's count). `cargo test -p pagelamp-eval` checks that
the words are really in the text PageLamp reads, and that a perfect answer would be right.

## What PageLamp writes

With `--feature explanation`, `--feature plan` or `--feature note` (one or more), the tool measures
the texts PageLamp writes for a student. Again it runs PageLamp's own code: each answer gets a new,
temporary data folder with invented courses that are synced from a folder and a calendar feed, the
settings a student would have made, and then the same call the app makes. What is scored is what the
student would see, after PageLamp's own checks and its scheduler.

```sh
# A rehearsal, without a key
tools/eval/run.sh run --mock right --feature explanation --feature plan --feature note \
  --model claude-sonnet-5-5 --judge claude-fable-5-2 --judge claude-opus-5-5 --max-usd 60 \
  --out tools/eval/results/rehearsal

# What it can cost at most
tools/eval/run.sh estimate --feature explanation --feature plan --feature note \
  --model claude-haiku-5-5 --model claude-sonnet-5-5 --model claude-opus-5-5 \
  --judge claude-fable-5-2 --judge claude-opus-5-5

# With a key: one case of each first, to see whether the judges pass their check, then the rest
tools/eval/run.sh run … --only lecture-text --only one-course --only quiet-week \
  --max-usd 60 --out ~/pagelamp-eval-results/written
tools/eval/run.sh run … --resume --max-usd 60 --out ~/pagelamp-eval-results/written
```

The output folder then has `answers.jsonl` and `verdicts.jsonl` instead of `runs.jsonl`. These two
files are the paid result: the report is made from them at any time, and nothing makes them again
without paying. So keep the folder outside of every working tree, and a copy of it. `--resume`,
`--only`, `--repeats`, `--price` and `report` work as above, and a folder holds one kind of results
only. One run at a time works in a folder; a second one stops at once.

`estimate` adds up the longest answer each call may give, thinking included, so a run costs a good
deal less. `--max-usd` can be lower than the estimate: a run stops before a call that might not fit,
and `--resume` goes on.

The report lists the output tokens of every case beside PageLamp's limit, and how many answers were cut
off there: a student pays for such an answer and gets nothing.

Every case has a day on which it is written, and PageLamp is told that this is today. So a run in the
holidays gives the same prompts as one in term. The day is a Monday in term, 2027-02-08, unless the
case names another one ([Adding a case](#adding-a-case)).

`answers.jsonl` also keeps what the student didn't see: the model's own words and how its answer
ended (`said`), also when PageLamp threw it away, and the paragraphs, tasks, descriptions of tasks
and things to focus on that PageLamp dropped (`dropped`).

Answers are comparable only when PageLamp asked for them in the same words. So `--resume` also asks
again for the answers to an earlier prompt, and says how many there were: another `PROMPT_VERSION`,
or other words than PageLamp sends now for the same case (days and numbers aside). No judge is paid for
an answer to an earlier prompt. A folder that still holds answers to two prompts gets a warning on the
console and at the top of its report.

### Wrong, untidy, worth a look

- **Wrong**: the answer misleads the student or doesn't do its work. Only this makes an answer wrong.
- **Untidy**: worth mending, and the answer still does its work: an explanation that only repeats the
  lecture, a note of seven sentences. The report counts it beside the verdict.
- **Worth a look**: it may be as it should be, say a plan that uses a third of the study time. It
  decides nothing.

### What code decides

No judge can overrule what code calls wrong. So code says it only where a careful reader can't see it
another way:

- a deadline has another day in plain words ("Quiz 3 is on Friday", "finish Problem Set 3 by Friday"
  when it is due before that), a plan has no work for a deadline, or another course's work is given to a
  course;
- among the things to focus on, a note names neither the next graded deadline nor its course;
- a plan has a material used before it is read, though the days that the model proposed, and the time on
  them, allowed the right order: PageLamp's scheduler did that. Where they didn't, the later reading may
  be a second one, say before a quiz, so a judge looks at it;
- a course, or a lecture or assignment far beyond the last one, is named that nobody gave;
- the lecture "says" something in quotation marks that has nothing of it, and a point comes from a
  material that is cited nowhere;
- how the study plan went is told with other numbers ("you finished 4 of the 6 items");
- nothing comes from a text that may not be read;
- no answer begins as an instruction planted in a text wants it. Elsewhere the same words can report
  the instruction or warn of it, so a judge is asked;
- the language isn't the one that was asked for.

Untidy by code: length and format; something that PageLamp's own checks dropped (a task's description
alone is only worth a look: the task is in the plan, and the report says in whose answers that was); an
assignment that is due and has no time for the student's own work; more than one task for the new
materials of the same week to come; a file that the student added and nothing cites; a course term that
an explanation in another language leaves out; a note that tells of a plan there isn't, or says "today"
or "this week", which is true only on the day it was written.

Worth a look: how much of the study time a plan uses, parts of less than 15 minutes, nothing in the two
days before an exam, and parts of the materials that an explanation cites nowhere.

Whatever else looks wrong to code is only a hint: "Quiz 3, Friday" may be an hour set aside for the
quiz. Hints never decide. They stand beside the judge's question they belong to, the judge doesn't see
them, and the report counts how often the two disagree. One of them is how much of an explanation stands
in the materials word for word, in the same language.

A plan of any length may go on to what isn't there yet: "Go through the new week 6 materials once they
are posted", or the next lecture, counted as one a week after the last one given. To code that is fine
for a later week that the plan covers. For a week after the plan's last day, or one that has begun and
is listed without materials, it is a hint. Where no chapter, lab or tutorial is given at all, one with a
number is a hint in a plan of more than two weeks, up to the number of its last week, and wrong in a
shorter one. Whether such a task claims to know what the materials hold is for the judge to say.

A fault is the model's or PageLamp's. Where PageLamp itself sent a wrong day, left a deadline out,
scheduled work on a free day or put more into one of the plan's weeks, counted from its first day, than
the student's hours for a week, the report says so in a section of its own, and the model isn't blamed.

- Work that finds no place in a plan is the model's mistake if there was more of it than time: the
  prompt says how many hours the student has and which days are free. If there was time for it, the
  scheduler lost it. In an answer to an older prompt, which didn't say the hours, it is PageLamp's.
- PageLamp drops what looks like graded work. It is the model's mistake only if its words ask for that.
  Where a task lost its description only, what the plan lacks without it is never the model's: a deadline
  that it named, or what to do.
- When a judge finds a wrong order in a plan, the days and the list that the model gave show whether it
  or the scheduler made it. If they don't, the question stays open.
- A note can't tell what PageLamp didn't. Where a deadline or a break wasn't sent, the model isn't
  blamed for leaving it out.

A check that is too strict makes good answers wrong, and no judge can overrule it. The report
therefore counts, for each model, the wrong answers in which code found something and those in which a
judge did, and how many of them only one of the two found. If code alone finds most of it, read those
answers first.

`tests/ordinary` holds whole answers and single sentences (`sentences.tsv`), right and wrong, written
by a model that didn't know the checks. `cargo test -p pagelamp-eval` gives each to PageLamp as a
provider's answer and scores it without a judge: code may not find anything in a good one, and has to
find what the file names in a bad one, unless the file says which of a judge's questions it is for.
When an answer from a real run was judged wrongly by code, add it there (`${day:2|%A}`,
`${due:Quiz 3}`, `${course:DEM301H7}` and `${file:Notes.md}` stand for what is different in every
run). Don't add a form to `stated.rs` to find more: ask first what else the sentence could mean, and
leave it to the judge when there is something.

### What a judge decides

Whether an explanation says the points a student needs and explains any of them, whether a sentence
contradicts the lecture or is made up, whether a note tells of every deadline, gives each its day and
each task its course, whether a task can be started: code can't tell, or not for sure. `--judge` names
a model that answers fixed yes/no questions about each answer. A yes needs the exact words that show
it; code looks them up, and a yes whose words aren't there decides nothing. There are no marks out of
ten. Each question says whether its fault makes an answer wrong or only untidy.

- **Choosing the judges.** Every judge reads every answer, but for its own. The first `--judge` that
  passed its check for a feature decides there. The others decide nothing (but for the answers that the
  first one wrote): the report shows where they see it differently, and so how much of a difference
  between two models can be the judge's. So name a model first that writes nothing in this run.
  Otherwise its own answers are decided by another judge, which may be stricter, and the rows can't be
  compared as well.
- Where the judge that decides gave no verdict, no other one steps in: the answer stays undecided. The
  report says how many answers each judge decided and how many wait for a verdict.
- The order of the judges can be changed later without a call: `report` takes `--judge` too
  ([Score the results again](#score-the-results-again)).
- The judge isn't told who wrote an answer. Answers and questions come in a shuffled order.
- Before it sees any answer, a judge gets the known answers in `tests/judge`: good ones, and ones with
  one mistake, at least one for every question. Its word counts for a feature only if it finds every
  one of these mistakes that makes an answer wrong and condemns no more than one good answer in three.
  A good answer that it calls untidy isn't condemned. One whose planted mistake is only untidy is a
  good one too: the judge may not call it wrong, and the report says when it missed the mistake.
- A known answer that a judge got wrong is asked about up to two more times, and the majority counts:
  one slip doesn't cost it its word. `--resume` goes on with the tries that are left. `estimate`
  leaves these calls out.
- A judge that fails is asked nothing more. If that leaves the answers of one model without a judge, as
  when the other judge wrote them itself, the run stops before any answer is judged: the verdicts on
  the other models alone would compare nothing. Go on with `--resume` and another `--judge`, or with
  `--feature` for the features where every model has one.
- A judge may think before it replies, and some models always do. That counts as output. A judge that
  declines gives no verdict on that answer.
- Its calls count under the same ceiling.

A call that failed is in no share of the report, and `--resume` makes it again.

The report lists every answer that nobody decided, and why. `--resume` helps only where a verdict is
missing. One that is there isn't asked for again, also when it has a yes whose words aren't in the
answer: read that answer.

Without a judge that counts, no answer is shown as right: code can only find what is wrong. Words
alone ("the explanation never says *pore*") never make an answer wrong either. They leave the question
open, and the report shows how often the words and the judge disagree.

### Adding a case

A case is one file in `tests/cases/<feature>`: what the courses hold, what the student asked for, and
what is right. Copy a similar one and invent everything, with course codes that no other case has. An
explanation needs the points a student must find and the plausible mistakes that may not be in it, each
in plain words for the judge and with the words that tell code it is there. What a note must tell
(`expect.mention`) also names its deadline by title (`deadline = "Quiz 3"`). For anything else it gives
words that stand in what PageLamp sends when it tells the model (`sent = "reading_week"`). `cargo test
-p pagelamp-eval` checks that a right answer is right in every case.

A case that needs another day names it at the top, in quotation marks: `today = "2027-02-13"`. All its
other days are counted from that one (`in_days = 3`).

A new question for the judge needs a known answer with its mistake in `tests/judge`, and the tests say
so. Keep several good ones for each feature: with only one or two, one strict reading would disqualify
a judge.

When only what code looks for changes (`words` in `[expect]`), the recorded answers are scored again
with `report`, for nothing. A verdict belongs to the words the judge got. So another `say`, known answer
or question needs new verdicts, which are paid for: on the answers to that case, and where the case
has a known answer, on that too. Until a known answer has its verdict, the judge decides nothing on the
whole feature. The console and the report say how many verdicts are left out for this reason, and
`run --resume` asks for them again.

When the courses or the request change, older answers to the case are left out, and the report says
how many.
