# Syllabus-reading evaluation

PageLamp's "Read the syllabus with AI" asks a model for a course's dates: the first and last day of
classes, breaks, the exam period, week numbers and the weekly schedule. PageLamp then checks every
date against the outline's own words. This tool measures how well that works with real models.

It runs PageLamp's own code, not a copy: each reading gets a new, temporary data folder, a course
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
     --max-usd 10 --out tools/eval/results/first
   ```

`report.md` and `report.json` are in the output folder, made from `runs.jsonl` (one line per
reading). `run.sh help` lists every option.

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
tools/eval/run.sh report --out tools/eval/results/first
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
  provider refused with an HTTP error counts as free, not an answer that began and then failed for
  the same reason.
- The ceiling covers everything in the output folder, so going on with `--resume` counts what was
  already spent.
- A reading that you interrupt isn't recorded, but the provider may bill it.
- A model without a price in PageLamp's table needs `--price <id>=<input>/<output>`, in US dollars per
  million tokens, from the provider's price page. For a model in the table the option is refused:
  PageLamp counts with its own price. If that is too low by now, give a lower `--max-usd`.

## When to run it

The outlines are for the school year 2026-27. PageLamp drops dates that are too far from today, so the
whole set can be read from November 8, 2026 to the end of May 2027. Outside of that the tool says so
and doesn't start. With `--only` you can still read the outlines that fit.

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
