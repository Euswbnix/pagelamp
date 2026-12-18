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
  key="$(/usr/bin/security find-generic-password -s "pagelamp-eval-$preset" -a pagelamp-eval -w)"
  # Something else stored by mistake (a password, say) must never be sent to the provider.
  if [[ "$preset" == "anthropic" && ! "$key" =~ ^sk-ant-[A-Za-z0-9_-]{40,}$ ]]; then
    echo "The keychain entry pagelamp-eval-anthropic isn't an Anthropic API key (they start with" \
      "sk-ant- and are long). Nothing was sent. Store the key again (README, \"Run it\")." >&2
    exit 1
  fi
  PAGELAMP_EVAL_KEY="$key" exec "$eval_binary" "$@"
fi
exec "$eval_binary" "$@"
