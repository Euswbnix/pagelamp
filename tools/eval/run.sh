#!/usr/bin/env bash
# Runs the evaluation of the AI features (tools/eval/README.md) with the provider's API key from
# the macOS keychain:
#
#   tools/eval/run.sh run --model claude-opus-5-5 --max-usd 2 --out ~/pagelamp-eval-results/first
#
# The key goes from the keychain straight into the evaluation's environment: it is never an
# argument, never printed, and not in the environment of the build. The evaluation sends it to
# its own provider only, and refuses a stored value that can't be one of that provider's keys.
# What the keys of a custom server look like nobody knows: each has an entry of its own.
# Commands that call no provider (estimate, report, run --mock …) don't open the keychain.
set -euo pipefail
# `bash -x run.sh` would print the key.
{ set +x; } 2>/dev/null

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

unset PAGELAMP_EVAL_KEY
# cargo itself says where it put the program. A guess could hand the key to an older build, or
# find none, when a target folder is set in the environment or in cargo's configuration.
eval_binary="$(
  cd "$root" &&
    cargo build --quiet --locked -p pagelamp-eval --message-format=json-render-diagnostics |
    sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' | tail -n 1
)"
if [[ ! -x "$eval_binary" ]]; then
  echo "cargo didn't say where it put the evaluation. Nothing was run." >&2
  exit 1
fi

# The evaluation makes its own temporary data folders. If anything ever opened the default one,
# it would be this, not the real one.
export PAGELAMP_HOME="${TMPDIR:-/tmp}/pagelamp-eval-no-home"

# "none", "optional <name>" or "required <name>": the evaluation knows its own options. The name
# is the preset's, and for a custom server it has the host: "custom-api.example.com".
need="$("$eval_binary" key-for "$@")"
entry="pagelamp-eval-${need#* }"
case "$need" in
  none)
    exec "$eval_binary" "$@"
    ;;
  optional*)
    # A server of one's own on this computer, which may take no key.
    key="$(/usr/bin/security find-generic-password -s "$entry" -a pagelamp-eval -w 2>/dev/null)" ||
      key=""
    ;;
  *)
    key="$(/usr/bin/security find-generic-password -s "$entry" -a pagelamp-eval -w)" || {
      echo "The keychain gave no key under $entry (README, \"Run it\"). Nothing was sent." >&2
      exit 1
    }
    ;;
esac
PAGELAMP_EVAL_KEY="$key" exec "$eval_binary" "$@"
