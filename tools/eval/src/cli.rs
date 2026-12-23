//! The command line. Parsed by hand, so that a key typed here by mistake is never repeated in
//! an error message: an argument that looks like a key, and one that isn't understood, is named
//! by its place, not its text.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use pagelamp_core::ai::Effort;
use pagelamp_llm::catalog::{self, Prices};

use crate::generation::run::Work;
use crate::generation::{self, Feature};
use crate::key::{EvalKey, KEY_VARIABLE, has_a_long_token, starts_like_a_key};
use crate::mock::{self, Manner};
use crate::record::SCAN;
use crate::report;
use crate::run::{self, Settings, Summary, dollars};
use crate::truth::{self, Fixture};

pub const USAGE: &str = "\
Measures PageLamp's AI features against invented courses (see tools/eval/README.md): the syllabus
reading, or with --feature what PageLamp writes.

  pagelamp-eval run      --model <id> --max-usd <n> --out <folder> [options]
  pagelamp-eval estimate --model <id> [options]      what a run may cost at most (no key)
  pagelamp-eval report   --out <folder> [--judge …]  score the records again and write the
                                                     report (no key, no calls)

  --feature <name>         explanation, plan or note; repeat it for more
  --judge <id>             with --feature: a model that answers what code can't decide. Repeat it:
                           each judges every answer but its own, and the first one decides.
                           Best is a first judge that no --model names

  --preset <id>            provider preset (default: anthropic)
  --model <id>             model id; repeat it to compare models
  --max-usd <n>            stop before a call that could take the total past this
  --repeats <n>            readings of each outline (answers to each case) by each model
                           (default: 1)
  --effort <level>         lowest (default, what PageLamp uses), low, medium or high
  --price <id>=<in>/<out>  US dollars per million tokens, only for a model PageLamp has no
                           price for
  --outlines <folder>      default: tools/eval/tests/outlines
  --only <id>              only this outline or case; repeat it for more
  --out <folder>           where the records, report.json and report.md go
  --resume                 go on with the records in --out
  --base-url <url>         the provider's address, where PageLamp lets it be set
  --mock <how>             rehearse with a mock server, no key, no money: it answers right,
                           flawed, obedient (to planted instructions; its judge finds
                           nothing) or broken

The API key is read from the PAGELAMP_EVAL_KEY environment variable only.";

/// The key a rehearsal uses; the real one stays out of it.
const REHEARSAL_KEY: &str = "rehearsal-key";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Run,
    Estimate,
    Report,
    Help,
}

/// A parsed command line.
#[derive(Clone, Debug)]
pub struct Args {
    pub command: Command,
    pub settings: Settings,
    pub outlines: PathBuf,
    pub only: BTreeSet<String>,
    /// What PageLamp writes, to be measured instead of the syllabus reading.
    pub features: BTreeSet<Feature>,
    pub judges: Vec<String>,
    pub mock: Option<Manner>,
    /// Only say whether the command needs a key, and which (`run.sh` asks before it opens the
    /// keychain).
    pub key_only: bool,
}

/// Whether a command needs the provider's key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyNeed {
    None,
    /// The provider may take none: a server of one's own on this computer.
    Optional,
    Required,
}

impl Args {
    pub fn key_need(&self) -> KeyNeed {
        let settings = &self.settings;
        let preset = pagelamp_llm::profile::preset(&settings.preset);
        let keyless = preset.is_none_or(|p| p.auth == pagelamp_llm::profile::Auth::None);
        if self.command != Command::Run || self.mock.is_some() || keyless {
            return KeyNeed::None;
        }
        // As PageLamp has it: many local servers take no key.
        let here = settings
            .base_url
            .as_deref()
            .and_then(|url| pagelamp_llm::check_base_url(url).ok())
            .is_some_and(|url| pagelamp_llm::is_loopback(&url));
        if settings.preset == "custom" && here {
            KeyNeed::Optional
        } else {
            KeyNeed::Required
        }
    }

    /// Which key it is: the preset, and for a server of one's own its address, so that a key
    /// stored for one server never goes to another.
    fn key_name(&self) -> Result<String> {
        let settings = &self.settings;
        if settings.preset != "custom" {
            return Ok(settings.preset.clone());
        }
        let url = settings.base_url.as_deref();
        let url = url.context("--base-url is missing: the server's address")?;
        let url = pagelamp_llm::check_base_url(url).context("--base-url")?;
        let host = url.host_str().context("--base-url has no host")?;
        let port = url.port().map(|port| format!(":{port}"));
        Ok(format!("custom-{host}{}", port.unwrap_or_default()))
    }
}

/// Parse the arguments after the program's name.
pub fn parse(args: &[String]) -> Result<Args> {
    // `key-for run …`: the wrapper's question, not a command for people.
    if let Some((first, rest)) = args.split_first()
        && first == "key-for"
    {
        return Ok(Args {
            key_only: true,
            ..parse(rest)?
        });
    }
    for (index, argument) in args.iter().enumerate() {
        let path = index > 0 && matches!(args[index - 1].as_str(), "--out" | "--outlines");
        if starts_like_a_key(argument) || (!path && has_a_long_token(argument)) {
            bail!(
                "argument {} looks like an API key. Keys are read from {KEY_VARIABLE} only: \
                 clear it from your shell's history, and replace the key if others can read that",
                index + 1
            );
        }
    }
    let command = match args.first().map(String::as_str) {
        Some("run") => Command::Run,
        Some("estimate") => Command::Estimate,
        Some("report") => Command::Report,
        None | Some("help" | "-h" | "--help") => Command::Help,
        Some(_) => bail!("the first argument must be run, estimate or report"),
    };
    let mut parsed = Args {
        command,
        settings: Settings {
            preset: "anthropic".into(),
            models: Vec::new(),
            effort: Effort::Lowest,
            repeats: 1,
            ceiling_micro_usd: 0,
            prices: BTreeMap::new(),
            base_url: None,
            rehearsal: false,
            out: PathBuf::new(),
            resume: false,
        },
        outlines: truth::default_outlines(),
        only: BTreeSet::new(),
        features: BTreeSet::new(),
        judges: Vec::new(),
        mock: None,
        key_only: false,
    };
    let mut ceiling = None;
    let mut rest = args.iter().enumerate().skip(1);
    while let Some((index, option)) = rest.next() {
        let settings = &mut parsed.settings;
        if option == "--resume" {
            settings.resume = true;
            continue;
        }
        // Named by its place: it might be a key.
        let known = USAGE
            .split_whitespace()
            .any(|word| word == option && word.starts_with("--"));
        if !known {
            bail!("argument {} isn't an option (see --help)", index + 1);
        }
        let (_, value) = rest
            .next()
            .ok_or_else(|| anyhow!("{option} needs a value"))?;
        let bad = || anyhow!("{option} can't take that value (see --help)");
        match option.as_str() {
            "--preset" => {
                let known = pagelamp_llm::profile::preset(value).ok_or_else(|| {
                    let presets = pagelamp_llm::profile::presets().iter();
                    let ids: Vec<&str> = presets.map(|p| p.id.as_str()).collect();
                    anyhow!("--preset takes one of: {}", ids.join(", "))
                })?;
                settings.preset = known.id.clone();
            }
            "--model" => {
                if !settings.models.contains(value) {
                    settings.models.push(value.clone());
                }
            }
            "--feature" => {
                parsed
                    .features
                    .insert(Feature::parse(value).ok_or_else(bad)?);
            }
            "--judge" => {
                if !parsed.judges.contains(value) {
                    parsed.judges.push(value.clone());
                }
            }
            "--max-usd" => ceiling = Some(micro_usd(value).ok_or_else(bad)?),
            "--repeats" => {
                let repeats = value.parse().ok().filter(|n| (1..=100).contains(n));
                settings.repeats = repeats.ok_or_else(bad)?;
            }
            "--effort" => {
                let levels = [Effort::Lowest, Effort::Low, Effort::Medium, Effort::High];
                let level = levels.into_iter().find(|e| e.as_str() == value);
                settings.effort = level.ok_or_else(bad)?;
            }
            "--price" => {
                let (model, prices) = price(value).ok_or_else(bad)?;
                settings.prices.insert(model, prices);
            }
            "--outlines" => parsed.outlines = value.into(),
            "--only" => {
                parsed.only.insert(value.clone());
            }
            "--out" => settings.out = value.into(),
            "--base-url" => settings.base_url = Some(value.clone()),
            "--mock" => parsed.mock = Some(Manner::parse(value).ok_or_else(bad)?),
            _ => bail!("argument {} isn't an option (see --help)", index + 1),
        }
    }
    let settings = &mut parsed.settings;
    // A provider whose address PageLamp fixes can only be replaced by a mock.
    let fixed = pagelamp_llm::profile::preset(&settings.preset)
        .is_some_and(|preset| !preset.base_url_editable);
    settings.rehearsal = parsed.mock.is_some() || (fixed && settings.base_url.is_some());
    if matches!(command, Command::Run | Command::Report) && settings.out.as_os_str().is_empty() {
        bail!("--out is missing: the folder for the results");
    }
    if matches!(command, Command::Run | Command::Estimate) && settings.models.is_empty() {
        bail!("--model is missing");
    }
    if settings.models.iter().any(|m| m == SCAN) {
        bail!("PageLamp's own scan is always in the report: no --model for it");
    }
    if command != Command::Report && parsed.features.is_empty() && !parsed.judges.is_empty() {
        bail!("--judge is for what PageLamp writes: name it with --feature");
    }
    if let Some(model) = settings.models.iter().find(|model| {
        let mut judges = generation::judge::of(&parsed.judges, model);
        !parsed.judges.is_empty() && judges.next().is_none()
    }) {
        bail!("no --judge for the answers of {model}: no model judges its own");
    }
    // A price that isn't used must not look as if it was.
    for model in settings
        .prices
        .keys()
        .filter(|_| command != Command::Report)
    {
        if !settings.models.contains(model) && !parsed.judges.contains(model) {
            bail!("--price names a model that no --model names, nor a --judge");
        }
        if catalog::lookup(&settings.preset, model).is_some() {
            bail!(
                "PageLamp has its own price for {model} (of {}) and counts with that, so --price \
                 can't replace it. If the model costs more now, lower --max-usd accordingly.",
                catalog::fetched()
            );
        }
    }
    if command == Command::Run {
        settings.ceiling_micro_usd = ceiling.context("--max-usd is missing: the cost ceiling")?;
        if parsed.mock.is_some() && settings.base_url.is_some() {
            bail!("--mock brings its own server: no --base-url with it");
        }
        if parsed.mock.is_some() && settings.preset != "anthropic" {
            bail!("--mock answers as the anthropic preset only");
        }
    }
    Ok(parsed)
}

/// "2.50" US dollars in micro-dollars, without floating point.
fn micro_usd(text: &str) -> Option<u64> {
    let (whole, cents) = text.split_once('.').unwrap_or((text, ""));
    let digits = |part: &str| part.bytes().all(|b| b.is_ascii_digit());
    if whole.is_empty() || cents.len() > 6 || !digits(whole) || !digits(cents) {
        return None;
    }
    let cents: u64 = format!("{cents:0<6}").parse().ok()?;
    whole
        .parse::<u64>()
        .ok()?
        .checked_mul(1_000_000)?
        .checked_add(cents)
}

/// "model=0.10/0.50". Cached tokens count as input: PageLamp sends none.
fn price(text: &str) -> Option<(String, Prices)> {
    let (model, prices) = text.rsplit_once('=')?;
    let (input, output) = prices.split_once('/')?;
    let input = micro_usd(input)?;
    let prices = Prices {
        input,
        output: micro_usd(output)?,
        cache_read: input,
        cache_write: input,
    };
    (!model.is_empty()).then(|| (model.to_string(), prices))
}

/// Run the command. `say` gets each line for the terminal.
pub async fn execute(
    args: Args,
    key: Arc<EvalKey>,
    say: &(dyn Fn(&str) + Send + Sync),
) -> Result<()> {
    if args.key_only {
        say(&match args.key_need() {
            KeyNeed::None => "none".to_string(),
            KeyNeed::Optional => format!("optional {}", args.key_name()?),
            KeyNeed::Required => format!("required {}", args.key_name()?),
        });
        return Ok(());
    }
    if args.command == Command::Help {
        say(USAGE);
        return Ok(());
    }
    // Everything written goes without the key, so it must be one that can be cut out.
    if let Some(problem) = key.too_short() {
        bail!(problem);
    }
    let out = &args.settings.out;
    // Before looking at what is there, and until the report is written.
    let _alone = match args.command {
        Command::Run => Some(take_folder(out)?),
        Command::Report | Command::Estimate | Command::Help => None,
    };
    let has = |file: &str| out.join(file).exists();
    let (readings, answers) = (has(run::RUNS_FILE), has(generation::run::ANSWERS_FILE));
    let other_kind = match args.command {
        Command::Run if args.features.is_empty() => answers,
        Command::Run => readings,
        // (Its report would be one on nothing, in place of the folder's own.)
        Command::Report => !args.features.is_empty() && readings && !answers,
        Command::Estimate | Command::Help => false,
    };
    if other_kind {
        bail!("that folder has results of the other kind: choose another one for these");
    }
    if args.command == Command::Report && !args.features.is_empty() && !answers {
        bail!("that folder has no answers to report on");
    }
    if !args.features.is_empty() || (args.command == Command::Report && answers && !readings) {
        return written(&args, key, say).await;
    }
    let fixtures = truth::load(&args.outlines, &args.only)?;
    match args.command {
        Command::Help => Ok(()),
        Command::Estimate => estimate(&args.settings, &fixtures, say).await,
        Command::Report => write_report(&args, &fixtures, &key, say),
        Command::Run => {
            let summary = match args.mock {
                Some(manner) => {
                    let mut settings = args.settings.clone();
                    let models = &settings.models;
                    let server = mock::start(&fixtures, models, REHEARSAL_KEY, manner).await;
                    settings.base_url = Some(server.uri());
                    let key = Arc::new(EvalKey::new(REHEARSAL_KEY));
                    run::run(&settings, &fixtures, key, say).await?
                }
                None => {
                    check_key(&args, &key)?;
                    run::run(&args.settings, &fixtures, key.clone(), say).await?
                }
            };
            say_summary(&args, &summary, "reading(s)", say);
            write_report(&args, &fixtures, &key, say)?;
            complete(summary.stopped.as_deref())
        }
    }
}

/// The file that keeps a second run out of a folder.
const LOCK_FILE: &str = "run.lock";

/// Keep other runs out of `out`: two of them would ask for the same answers, each under a ceiling
/// of its own. It lasts as long as the returned file is open, so no crash leaves it behind.
fn take_folder(out: &Path) -> Result<File> {
    std::fs::create_dir_all(out).with_context(|| format!("could not make {}", out.display()))?;
    let path = out.join(LOCK_FILE);
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .with_context(|| format!("could not open {}", path.display()))?;
    // (A program that this one is starting holds its open files for a moment.)
    for _ in 0..50 {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(5)),
            Err(TryLockError::Error(err)) => {
                return Err(err).with_context(|| format!("could not lock {}", path.display()));
            }
        }
    }
    bail!("another run is working in this folder: wait for it, or choose another one")
}

async fn estimate(
    settings: &Settings,
    fixtures: &[Fixture],
    say: &(dyn Fn(&str) + Send + Sync),
) -> Result<()> {
    let plans = run::plan(settings, fixtures).await?;
    say(&format!(
        "{} outlines, {} reading(s) each; prices of {}. At most, when every call works the first \
         time:",
        fixtures.len(),
        settings.repeats,
        catalog::fetched()
    ));
    for plan in &plans {
        say(&format!(
            "  {}: {} readings, {} input and {} output tokens, {}",
            plan.model,
            plan.readings,
            plan.input_tokens,
            plan.output_tokens,
            plan.micro_usd
                .map_or("price unknown (--price)".to_string(), dollars)
        ));
    }
    if plans.len() > 1
        && let Some(total) = plans.iter().map(|p| p.micro_usd).sum::<Option<u64>>()
    {
        say(&format!("  together: {}", dollars(total)));
    }
    // A run only starts a reading when this much is left.
    let room = plans.iter().map(|p| p.room_micro_usd).max().unwrap_or(0);
    say_room(room, say);
    Ok(())
}

/// The same commands for what PageLamp writes.
async fn written(args: &Args, key: Arc<EvalKey>, say: &(dyn Fn(&str) + Send + Sync)) -> Result<()> {
    let mut features: Vec<Feature> = args.features.iter().copied().collect();
    if features.is_empty() {
        // A report on whatever is there.
        let records = generation::run::read_answers(&args.settings.out)?;
        let there: BTreeSet<Feature> = records.iter().map(|record| record.feature).collect();
        features = there.into_iter().collect();
    }
    let cases = generation::case::load(&generation::case::default_cases(), &features, &args.only)?;
    let known = generation::judge::load_known(&generation::judge::default_known(), &features)?;
    let work = Work {
        cases: &cases,
        judges: &args.judges,
        known: &known,
    };
    if args.command == Command::Estimate {
        return estimate_written(&args.settings, &work, say).await;
    }
    let mut stopped = None;
    if args.command == Command::Run {
        let summary = match args.mock {
            Some(manner) => {
                let mut settings = args.settings.clone();
                let models = [&settings.models[..], &args.judges].concat();
                let server =
                    generation::mock::start(&cases, &known, &models, REHEARSAL_KEY, manner).await;
                settings.base_url = Some(server.uri());
                let key = Arc::new(EvalKey::new(REHEARSAL_KEY));
                generation::run::run(&settings, &work, key, say).await?
            }
            None => {
                check_key(args, &key)?;
                generation::run::run(&args.settings, &work, key.clone(), say).await?
            }
        };
        say_summary(args, &summary, "call(s)", say);
        stopped = summary.stopped;
    }
    let out = &args.settings.out;
    let answers = generation::run::read_answers(out)?;
    let verdicts = generation::run::read_verdicts(out)?;
    // Without --judge they decide in the order of the report that is there.
    let before = std::fs::read_to_string(out.join("report.json")).ok();
    let before = before.and_then(|json| serde_json::from_str::<serde_json::Value>(&json).ok());
    let order: Option<Vec<String>> =
        before.and_then(|report| serde_json::from_value(report["judge_order"].clone()).ok());
    let order = match order {
        Some(order) if args.judges.is_empty() => order,
        _ => args.judges.clone(),
    };
    let report = generation::report::report(&cases, &known, &answers, &verdicts, &order);
    let json = serde_json::to_string_pretty(&report)?;
    std::fs::write(out.join("report.json"), key.redact(&format!("{json}\n")))?;
    let markdown = generation::report::markdown(&cases, &report);
    std::fs::write(out.join("report.md"), key.redact(&markdown))?;
    if report.mixes_prompts() {
        say(
            "These answers are to different prompts, so the rows can't be compared as they stand \
             (see the report).",
        );
    }
    if report.outdated_verdicts > 0 {
        say(&format!(
            "{} recorded verdict(s) are on other words than today's and don't count: an answer, \
             its case, a known answer or a question changed since. run --resume asks for them \
             again.",
            report.outdated_verdicts
        ));
    }
    for judge in report.guessed() {
        say(&format!(
            "{} decides on {}, because it began first. Nobody said which judge comes first: name \
             them with --judge, as the run did.",
            judge.judge,
            judge.feature.title()
        ));
    }
    for model in &report.models {
        say(&format!(
            "  {}, {}: {} right, {} wrong, {} nobody decided, {} not answered",
            model.name,
            model.feature.title(),
            model.right,
            model.wrong,
            model.undecided,
            model.not_answered - model.failed
        ));
        say_failed(model.failed, say);
    }
    for judge in report.judges.iter().filter(|judge| !judge.counts) {
        say(&format!(
            "  {} doesn't count as a judge of {}: it found {} planted mistakes and left {} good \
             answers alone",
            judge.judge,
            judge.feature.title(),
            judge.found.show(),
            judge.left_alone.show()
        ));
    }
    say(&format!("Report: {}", out.join("report.md").display()));
    complete(stopped.as_deref())
}

/// Whoever started the run may read nothing of it but how it ended. So one that stopped early ends
/// with an error, after its report.
fn complete(stopped: Option<&str>) -> Result<()> {
    ensure!(stopped.is_none(), "The run stopped early (see above).");
    Ok(())
}

async fn estimate_written(
    settings: &Settings,
    work: &Work<'_>,
    say: &(dyn Fn(&str) + Send + Sync),
) -> Result<()> {
    let estimates = generation::run::estimate(settings, work).await?;
    say(&format!(
        "{} cases, {} answer(s) each; prices of {}. At most, when every call works the first time:",
        work.cases.len(),
        settings.repeats,
        catalog::fetched()
    ));
    let line = |what: &str, cost: &generation::run::Cost| {
        format!(
            "  {what}: {} calls, {} input and {} output tokens, {}",
            cost.calls,
            cost.input_tokens,
            cost.output_tokens,
            cost.micro_usd
                .map_or("price unknown (--price)".to_string(), dollars)
        )
    };
    for (model, feature, cost) in &estimates.writing {
        say(&line(&format!("{model} writes {}", feature.title()), cost));
    }
    for (judge, cost) in &estimates.judging {
        say(&line(
            &format!("{judge} judges, its own check included"),
            cost,
        ));
    }
    if work.judges.len() > 1 {
        say(
            "  (Every judge that passes its check judges all the answers it didn't write. The word \
             of the first one counts.)",
        );
    }
    if !work.judges.is_empty() {
        say(
            "  (A known answer that a judge gets wrong is asked about up to two more times. Those \
             calls aren't in here.)",
        );
    }
    let writing = estimates.writing.iter().map(|(_, _, cost)| cost.micro_usd);
    let judging = estimates.judging.iter().map(|(_, cost)| cost.micro_usd);
    if let Some(total) = writing.chain(judging).sum::<Option<u64>>() {
        say(&format!("  together: {}", dollars(total)));
    }
    say_room(estimates.room_micro_usd, say);
    Ok(())
}

/// What a run keeps free, for `--max-usd`.
fn say_room(room_micro_usd: u64, say: &(dyn Fn(&str) + Send + Sync)) {
    if room_micro_usd > 0 {
        say(&format!(
            "Give --max-usd {} more: a run keeps that free for a call that fails or needs a \
             repair, and stops when it can't.",
            dollars(room_micro_usd)
        ));
    }
}

/// Whether the key can be used for the run at all. Nothing is sent.
fn check_key(args: &Args, key: &EvalKey) -> Result<()> {
    let need = args.key_need();
    if need == KeyNeed::Required && !key.is_present() {
        bail!("{KEY_VARIABLE} isn't set (tools/eval/run.sh sets it)");
    }
    if need != KeyNeed::None
        && let Some(preset) = pagelamp_llm::profile::preset(&args.settings.preset)
        && let Some(problem) = key.problem(preset)
    {
        bail!(problem);
    }
    Ok(())
}

fn say_summary(args: &Args, summary: &Summary, what: &str, say: &(dyn Fn(&str) + Send + Sync)) {
    say(&format!(
        "{} {what} made; {} of the {} ceiling used.",
        summary.readings,
        dollars(summary.charged_micro_usd),
        dollars(args.settings.ceiling_micro_usd)
    ));
    if let Some(why) = &summary.stopped {
        say(&format!("Stopped early: {why}."));
    }
}

/// Calls that failed are in none of a model's counts.
fn say_failed(failed: u32, say: &(dyn Fn(&str) + Send + Sync)) {
    if failed > 0 {
        say(&format!(
            "    and {failed} failed: --resume makes them again"
        ));
    }
}

/// `report.json` and `report.md` from the records in `--out`.
fn write_report(
    args: &Args,
    fixtures: &[Fixture],
    key: &EvalKey,
    say: &(dyn Fn(&str) + Send + Sync),
) -> Result<()> {
    let out = &args.settings.out;
    let records = run::read_records(out)?;
    let report = report::report(fixtures, &records);
    let json = serde_json::to_string_pretty(&report)?;
    std::fs::write(out.join("report.json"), key.redact(&format!("{json}\n")))?;
    let markdown = report::markdown(fixtures, &report);
    std::fs::write(out.join("report.md"), key.redact(&markdown))?;
    for model in &report.models {
        say(&format!(
            "  {}: {}/{} right",
            model.name, model.right, model.answered
        ));
        say_failed(model.failed, say);
        if model.blocked > 0 {
            say(&format!("    and {} not sent by PageLamp", model.blocked));
        }
    }
    say(&format!("Report: {}", out.join("report.md").display()));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn a_run_names_its_models_its_ceiling_and_its_folder() {
        let parsed = parse(&args(
            "run --model demo-a --model demo-b --model demo-a --max-usd 2.5 --repeats 3 \
             --out results --effort low --price demo-b=0.10/0.5 --only w01 --resume",
        ))
        .unwrap();
        let settings = &parsed.settings;
        assert_eq!(settings.models, ["demo-a", "demo-b"]);
        assert_eq!(settings.ceiling_micro_usd, 2_500_000);
        assert_eq!((settings.repeats, settings.effort), (3, Effort::Low));
        let price = settings.prices["demo-b"];
        assert_eq!((price.input, price.output), (100_000, 500_000));
        assert!(settings.resume && !settings.rehearsal);
        assert!(parsed.only.contains("w01"));

        for missing in [
            "run --model demo-a --out results",
            "run --max-usd 1 --out results",
            "run --model demo-a --max-usd 1",
            "run --model demo-a --max-usd",
            "run --model demo-a --max-usd 1e3 --out results",
            "run --model demo-a --max-usd -1 --out results",
            "report",
            "estimate",
        ] {
            assert!(parse(&args(missing)).is_err(), "{missing}");
        }
    }

    /// There is no option for the key, and a key typed anyway isn't repeated.
    #[test]
    fn a_key_on_the_command_line_is_refused_without_repeating_it() {
        const KEY: &str = "sk-demo-not-a-real-key";
        for line in [
            format!("run --api-key {KEY}"),
            format!("run {KEY}"),
            format!("{KEY} run"),
            format!("run --key={KEY}"),
            format!("run --max-usd {KEY}"),
            format!("run --effort {KEY}"),
            format!("estimate --preset {KEY}"),
            format!("estimate --model {KEY}"),
            format!("run --mock right --model {KEY} --max-usd 1 --out results"),
            format!("report --out results --only {KEY}"),
            format!("report --out {KEY}"),
            format!("report --out results --outlines {KEY}"),
            format!("estimate --model demo-a --price {KEY}=1/2"),
            format!("estimate --model demo-a --base-url https://api.example.com/{KEY}"),
            format!("key-for run --preset {KEY}"),
            // Without a prefix that PageLamp knows.
            "estimate --model 0123456789abcdef0123456789abcdef".to_string(),
        ] {
            let err = format!("{:#}", parse(&args(&line)).unwrap_err());
            assert!(
                !err.contains(KEY) && !err.contains("0123456789abcdef"),
                "{err}"
            );
        }
        // A value that isn't known and doesn't look like a key isn't repeated either.
        let err = parse(&args("estimate --preset hunter2 --model demo-a")).unwrap_err();
        let err = format!("{err:#}");
        assert!(
            !err.contains("hunter2") && err.contains("anthropic"),
            "{err}"
        );
        let only = BTreeSet::from(["hunter2".to_string()]);
        let err = format!(
            "{:#}",
            truth::load(&truth::default_outlines(), &only).unwrap_err()
        );
        assert!(!err.contains("hunter2"), "{err}");
    }

    /// PageLamp's estimate and ledger count with the table's price, whatever is given here.
    #[test]
    fn a_price_that_would_not_be_used_is_refused() {
        let refused = |line: &str| format!("{:#}", parse(&args(line)).unwrap_err());
        let known = refused("estimate --model claude-opus-5-5 --price claude-opus-5-5=1/2");
        assert!(
            known.contains("has its own price for claude-opus-5-5"),
            "{known}"
        );
        let other = refused("estimate --model demo-a --price demo-b=1/2");
        assert!(other.contains("no --model names"), "{other}");
        assert!(parse(&args("estimate --model demo-a --price demo-a=1/2")).is_ok());
    }

    #[test]
    fn what_is_written_needs_a_judge_that_didn_t_write_it() {
        let parsed = |line: &str| parse(&args(&format!("estimate {line}")));
        let refused = |line: &str| format!("{:#}", parsed(line).unwrap_err());
        let both = parsed(
            "--feature note --feature plan --model demo-a --model demo-b --judge demo-b \
             --judge demo-a --judge demo-b --price demo-b=1/2",
        )
        .unwrap();
        assert_eq!(
            both.features,
            BTreeSet::from([Feature::Plan, Feature::Note])
        );
        assert_eq!(both.judges, ["demo-b", "demo-a"]);
        // Without a judge code still finds what it can.
        assert!(parsed("--feature note --model demo-a").is_ok());
        let own = refused("--feature note --model demo-a --model demo-b --judge demo-a");
        assert!(own.contains("no model judges its own"), "{own}");
        assert!(refused("--model demo-a --judge demo-b").contains("--feature"));
        // The syllabus reading isn't one of them.
        assert!(parsed("--feature calendar --model demo-a").is_err());
        assert!(refused("--feature note --model demo-a --price demo-c=1/2").contains("--judge"));
        // A judge is paid too, so its price counts.
        let price = "--feature note --model demo-a --judge demo-c --price demo-c=1/2";
        assert!(parsed(price).is_ok());
    }

    /// One entry for every server would send the key of one to another.
    #[test]
    fn a_key_is_stored_for_one_server() {
        let name = |line: &str| {
            let line = format!("key-for run --model demo-a --max-usd 1 --out results {line}");
            parse(&args(&line)).unwrap().key_name()
        };
        let custom = |url: &str| name(&format!("--preset custom --base-url {url}"));
        for (url, expected) in [
            ("https://api.example.com/v1", "custom-api.example.com"),
            ("https://API.example.com/other/v1", "custom-api.example.com"),
            ("https://host-b.example/v1", "custom-host-b.example"),
            ("http://127.0.0.1:8080/v1", "custom-127.0.0.1:8080"),
            ("http://127.0.0.1:9090/v1", "custom-127.0.0.1:9090"),
        ] {
            assert_eq!(custom(url).unwrap(), expected);
        }
        assert_eq!(name("").unwrap(), "anthropic");
        assert_eq!(name("--preset openai").unwrap(), "openai");
        // Without an address there is no key to look for.
        assert!(name("--preset custom").is_err());
        assert!(
            custom("http://api.example.com/v1").is_err(),
            "not over plain http"
        );
    }

    /// What `run.sh` asks before it opens the keychain.
    #[test]
    fn only_a_run_at_a_provider_needs_its_key() {
        let need = |line: &str| {
            let parsed = parse(&args(&format!("key-for {line}"))).unwrap();
            assert!(parsed.key_only);
            parsed.key_need()
        };
        let run = "run --model demo-a --max-usd 1 --out results";
        assert_eq!(need(run), KeyNeed::Required);
        assert_eq!(need(&format!("{run} --preset openai")), KeyNeed::Required);
        for keyless in ["--mock right", "--preset ollama", "--preset lm_studio"] {
            assert_eq!(
                need(&format!("{run} {keyless}")),
                KeyNeed::None,
                "{keyless}"
            );
        }
        for free in ["help", "estimate --model demo-a", "report --out results"] {
            assert_eq!(need(free), KeyNeed::None, "{free}");
        }
        // A server of one's own on this computer may take no key; elsewhere it needs one.
        for (url, expected) in [
            ("http://127.0.0.1:8080/v1", KeyNeed::Optional),
            ("http://localhost:8080/v1", KeyNeed::Optional),
            ("https://api.example.com/v1", KeyNeed::Required),
            ("https://localhost.example.com/v1", KeyNeed::Required),
        ] {
            let line = format!("{run} --preset custom --base-url {url}");
            assert_eq!(need(&line), expected, "{url}");
        }
    }

    #[test]
    fn dollars_are_read_exactly() {
        assert_eq!(micro_usd("0.1"), Some(100_000));
        assert_eq!(micro_usd("12"), Some(12_000_000));
        assert_eq!(micro_usd("0.000001"), Some(1));
        for bad in ["", ".5", "1,5", "0.0000001", "one", "-1", "+1"] {
            assert_eq!(micro_usd(bad), None, "{bad}");
        }
    }
}
