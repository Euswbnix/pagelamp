#!/usr/bin/env bash
# Runs the syllabus-reading evaluation (tools/eval/README.md) with the provider's API key from
# the macOS keychain:
#
#   tools/eval/run.sh run --model claude-opus-5-5 --max-usd 2 --out tools/eval/results/first
#
# The key goes from the keychain straight into the evaluation's environment: it is never an
# argument, never printed, and not in the environment of the build. Commands that call no
# provider (estimate, report, run --mock …) don't open the keychain.
set -euo pipefail
# `bash -x run.sh` would print the key.
{ set +x; } 2>/dev/null

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

# Only a real run needs a key, and each provider has its own.
needs_key=false
[[ "${1:-}" == "run" ]] && needs_key=true
preset="anthropic"
previous=""
for argument in "$@"; do
  [[ "$argument" == "--mock" ]] && needs_key=false
  [[ "$previous" == "--preset" ]] && preset="$argument"
  previous="$argument"
done
[[ "$preset" == "ollama" || "$preset" == "lm_studio" ]] && needs_key=false

unset PAGELAMP_EVAL_KEY
(cd "$root" && cargo build --quiet --locked -p pagelamp-eval)
eval_binary="${CARGO_TARGET_DIR:-$root/target}/debug/pagelamp-eval"

# The evaluation makes its own temporary data folders. If anything ever opened the default one,
# it would be this, not the real one.
export PAGELAMP_HOME="${TMPDIR:-/tmp}/pagelamp-eval-no-home"

if [[ "$needs_key" == true ]]; then
  PAGELAMP_EVAL_KEY="$(/usr/bin/security find-generic-password \
    -s "pagelamp-eval-$preset" -a pagelamp-eval -w)" exec "$eval_binary" "$@"
fi
exec "$eval_binary" "$@"
