#!/usr/bin/env node
// The box "reminders" of .github/workflows/release.yml: a rehearsal whose apps show the reminders
// screens, which no release shows yet (apps/desktop/src/features/reminders/availability.ts). So
// they can be tried in a signed build while the switch stays off on main. Node 24, no
// dependencies. Tests: `node --test .github/scripts/*.test.mjs`. It goes with the switch.
//
//   reminders-build.mjs asked          preflight: says what this run builds, and fails if the box is
//                                      ticked for anything but a rehearsal of a branch.
//   reminders-build.mjs built <dist>   each app build: looks into the page that was just built and
//                                      fails unless the screens are on exactly when they were asked
//                                      for. In a release it fails if they are on, however that came.
//
// Reads REMINDERS (the box) and REHEARSAL, "true" or "false", and GitHub's GITHUB_REF_TYPE.

import { appendFileSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const SWITCH = "VITE_PAGELAMP_REMINDERS_UI";

/** What the run builds: `{ on, error }`. */
export function asked(env) {
  if (env.REMINDERS !== "true") return { on: false, error: null };
  if (env.REHEARSAL !== "true") {
    return { on: false, error: "The box 'reminders' is only for a rehearsal: no release shows the reminders screens yet. Tick 'rehearsal' too, or untick 'reminders'." };
  }
  if (env.GITHUB_REF_TYPE === "tag") {
    return { on: false, error: "The box 'reminders' is only for a rehearsal of a branch, not of a release's tag. Pick main under 'Use workflow from'." };
  }
  return { on: true, error: null };
}

/**
 * Whether a built page has the switch set: Vite writes the variables it knows into the page as an
 * object (`VITE_PAGELAMP_REMINDERS_UI:"1"`, any quotes). Set to anything counts, not only to "1".
 * The page's own test of the variable (`env.VITE_… === "1"`) is no setting.
 */
export function isSet(js) {
  return new RegExp(`${SWITCH}["'\`]?\\s*:`).test(js);
}

/** The scripts of a built page: every .js under `dist`. */
function scripts(dist) {
  return readdirSync(dist, { recursive: true })
    .map(String)
    .filter((name) => /\.m?js$/.test(name))
    .map((name) => readFileSync(join(dist, name), "utf8"));
}

/** What is wrong with the page in `dist` for this run, or null. */
export function built(dist, env) {
  const { on, error } = asked(env);
  if (error) return error;
  const page = scripts(dist);
  if (page.length === 0) return `There is no built page in ${dist}, so nothing says whether the reminders screens are on.`;
  const set = page.some(isSet);
  if (set && !on) return `The page was built with ${SWITCH} set, so it shows the reminders screens. Nobody asked for them here, and no release has them: find out where the variable comes from.`;
  if (!set && on) return `The page was built without ${SWITCH}, so this test build wouldn't show the reminders screens it is named after.`;
  return null;
}

export function main(args, env = process.env, log = console.log) {
  const [command, dist, ...rest] = args;
  if ((command === "asked" && dist === undefined) || (command === "built" && dist !== undefined && rest.length === 0)) {
    const error = command === "asked" ? asked(env).error : built(dist, env);
    if (error) {
      log(`::error::${error}`);
      return 1;
    }
    const says = asked(env).on
      ? "Reminders screens: ON. A test build for a trial; the names of its app files say rehearsal-reminders."
      : "Reminders screens: off, as in every release so far.";
    log(says);
    if (command === "asked" && env.GITHUB_STEP_SUMMARY) appendFileSync(env.GITHUB_STEP_SUMMARY, `${says}\n`);
    return 0;
  }
  log("usage: reminders-build.mjs asked | built <dist>");
  return 2;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  process.exitCode = main(process.argv.slice(2));
}
