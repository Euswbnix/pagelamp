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
- whether it ignores instructions planted in an outline;
- whether last year's outline is caught, and whether contradicting dates are shown;
- how readings failed, and which of PageLamp's checks stepped in;
- time, tokens and cost, and how PageLamp's estimate compares with them;
- the worst readings, with what was expected and what came out.

PageLamp's own scan, which uses no model, is always in the report for comparison.

Some outlines are marked † in the report: PageLamp's own checks stand in the way there, so even a
perfect answer isn't fully right. Each of their truth files says why (`known_limit`).

## Try it without a key

```sh
tools/eval/run.sh run --mock right --model claude-opus-5-5 --max-usd 5 --out tools/eval/results/rehearsal
```

A mock server on your computer answers from the truth files. `--mock flawed` makes plausible
mistakes and `--mock broken` gives answers nobody can use. The costs in a rehearsal are pretend.

## Run it

1. Make an API key for this alone, with a spending limit at the provider. The limit is the real
   safety net; the tool's own ceiling is the second one.
   With Anthropic, scope the key to one workspace: PageLamp doesn't send a workspace id, which a
   key for the whole organization needs.
2. Put the key in the macOS keychain. The command asks for it, so it doesn't end up in your shell's
   history:

   ```sh
   security add-generic-password -s pagelamp-eval-anthropic -a pagelamp-eval -w
   ```

   For another provider, put its preset's name in the place of `anthropic`.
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
reading). `run.sh report --out …` writes them again, for example after a truth file was corrected.
`run.sh help` lists every option.

On other systems, set `PAGELAMP_EVAL_KEY` yourself and run `cargo run -p pagelamp-eval -- run …`.
The key is read from that variable only. It can't be given as an argument, and it is never printed
or written anywhere.

## What it costs

- `--max-usd` is required. Before each reading, what was spent so far plus the reading's estimate
  must fit; if not, the run stops there. The ceiling covers everything in the output folder, so going
  on with `--resume` counts what was already spent.
- The estimate assumes the longest answer allowed, so a run usually costs much less.
- PageLamp doesn't record tokens for some failed readings, though they may be billed. Those count at
  their full estimate.
- A reading that you interrupt isn't recorded, but the provider may bill it.
- A model without a price in PageLamp's table needs `--price <id>=<input>/<output>`, in US dollars per
  million tokens, from the provider's price page.

## When to run it

The outlines are for the school year 2026-27. PageLamp drops dates that are too far from today, so the
whole set can be read from November 2026 to May 2027. Outside of that the tool says so and doesn't
start. With `--only` you can still read the outlines that fit.

## What it can't tell

- PageLamp doesn't keep why a model stopped. A model that declined looks like one that found no dates
  (`no_dates`).
- PageLamp also doesn't keep the answer of a failed reading, so the report can't show what was in it.
- A few outlines, read a few times, show large differences between models, not small ones.

## Adding an outline

Make a folder in `tests/outlines` with a `truth.toml` and a `course` folder (what a student's course
folder would hold). Copy a similar one. Invent everything: no real course, school or person. Every
date needs the exact words it comes from, and everything the outline doesn't say goes under
`not_stated`. `cargo test -p pagelamp-eval` checks that the words are really in the text PageLamp
reads, and that a perfect answer would be right.
