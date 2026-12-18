//! The command line. Parsed by hand, so that a key typed here by mistake is never repeated in
//! an error message: what isn't understood is named by its place, not its text.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use pagelamp_core::ai::Effort;
use pagelamp_llm::catalog::{self, Prices};

use crate::key::{EvalKey, KEY_VARIABLE};
use crate::mock::{self, Manner};
use crate::record::SCAN;
use crate::report;
use crate::run::{self, Settings, dollars};
use crate::truth::{self, Fixture};

pub const USAGE: &str = "\
Measures PageLamp's AI syllabus reading against invented outlines (see tools/eval/README.md).

  pagelamp-eval run      --model <id> --max-usd <n> --out <folder> [options]
  pagelamp-eval estimate --model <id> [options]      what a run may cost at most (no key)
  pagelamp-eval report   --out <folder>              write the report again from the records

  --preset <id>            provider preset (default: anthropic)
  --model <id>             model id; repeat it to compare models
  --max-usd <n>            stop before a reading that could take the total past this
  --repeats <n>            readings of each outline by each model (default: 1)
  --effort <level>         lowest (default, what PageLamp uses), low, medium or high
  --price <id>=<in>/<out>  US dollars per million tokens, for a model PageLamp has no price for
  --outlines <folder>      default: tools/eval/tests/outlines
  --only <id>              only this outline; repeat it for more
  --out <folder>           where runs.jsonl, report.json and report.md go
  --resume                 go on with the records in --out
  --base-url <url>         the provider's address, where PageLamp lets it be set
  --mock right|flawed|broken   rehearse with a mock server: no key, no money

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
    pub mock: Option<Manner>,
}

/// Parse the arguments after the program's name.
pub fn parse(args: &[String]) -> Result<Args> {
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
        mock: None,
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
            "--preset" => settings.preset = value.clone(),
            "--model" => {
                if !settings.models.contains(value) {
                    settings.models.push(value.clone());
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
    if args.command == Command::Help {
        say(USAGE);
        return Ok(());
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
                    let preset = pagelamp_llm::profile::preset(&args.settings.preset);
                    let needs_key =
                        preset.is_some_and(|p| p.auth != pagelamp_llm::profile::Auth::None);
                    if needs_key && !key.is_present() {
                        bail!("{KEY_VARIABLE} isn't set (tools/eval/run.sh sets it)");
                    }
                    run::run(&args.settings, &fixtures, key.clone(), say).await?
                }
            };
            say(&format!(
                "{} reading(s) made; {} of the {} ceiling used.",
                summary.readings,
                dollars(summary.charged_micro_usd),
                dollars(args.settings.ceiling_micro_usd)
            ));
            if let Some(why) = &summary.stopped {
                say(&format!("Stopped early: {why}."));
            }
            write_report(&args, &fixtures, &key, say)
        }
    }
}

async fn estimate(
    settings: &Settings,
    fixtures: &[Fixture],
    say: &(dyn Fn(&str) + Send + Sync),
) -> Result<()> {
    let plans = run::plan(settings, fixtures).await?;
    say(&format!(
        "{} outlines, {} reading(s) each; prices of {}. At most:",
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
    Ok(())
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
            model.name, model.right, model.readings
        ));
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
        ] {
            let err = format!("{:#}", parse(&args(&line)).unwrap_err());
            assert!(!err.contains(KEY), "{err}");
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
