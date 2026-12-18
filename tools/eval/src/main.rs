//! `pagelamp-eval`: see the crate's documentation and `tools/eval/README.md`.

use std::process::ExitCode;
use std::sync::Arc;

use pagelamp_eval::cli;
use pagelamp_eval::key::EvalKey;

fn main() -> ExitCode {
    // SAFETY: the first statement of `main`: no thread has started yet.
    let key = Arc::new(unsafe { EvalKey::take_from_environment() });
    let args: Vec<String> = std::env::args().skip(1).collect();
    let say = {
        let key = key.clone();
        move |line: &str| println!("{}", key.redact(line))
    };
    let result = cli::parse(&args).and_then(|args| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?
            .block_on(cli::execute(args, key.clone(), &say))
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{}", key.redact(&format!("{err:#}")));
            ExitCode::FAILURE
        }
    }
}
