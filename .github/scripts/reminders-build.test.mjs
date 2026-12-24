// Tests for reminders-build.mjs, and for how release.yml and update-channels.sh use it:
// `node --test .github/scripts/*.test.mjs`.
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, describe, it } from "node:test";
import { fileURLToPath } from "node:url";

import { asked, built, isSet, main } from "./reminders-build.mjs";

const TRIAL = { REHEARSAL: "true", REMINDERS: "true", GITHUB_REF_TYPE: "branch" };
const REHEARSAL = { REHEARSAL: "true", REMINDERS: "false", GITHUB_REF_TYPE: "branch" };
// A pushed tag: there are no boxes, and the workflow's `inputs.… == true` is false.
const RELEASE = { REHEARSAL: "false", REMINDERS: "false", GITHUB_REF_TYPE: "tag" };

const folders = [];
after(() => folders.forEach((dir) => rmSync(dir, { recursive: true })));
/** A built page with one script, as Vite lays it out. */
function page(js) {
  const dist = mkdtempSync(join(tmpdir(), "reminders-build-"));
  folders.push(dist);
  mkdirSync(join(dist, "assets"));
  writeFileSync(join(dist, "index.html"), "<script src=assets/index-x.js></script>");
  if (js !== null) writeFileSync(join(dist, "assets", "index-x.js"), js);
  return dist;
}
// Two lines of a real build of this repository, shortened.
const TESTS_IT = 'function on(e,t){return mock(e,t)||e.VITE_PAGELAMP_REMINDERS_UI===`1`}';
const OFF = `${TESTS_IT}var UI=on({BASE_URL:\`/\`,DEV:!1,MODE:\`production\`,PROD:!0,SSR:!1});`;
const ON = `${TESTS_IT}var UI=on({BASE_URL:\`/\`,DEV:!1,MODE:\`production\`,PROD:!0,SSR:!1,VITE_PAGELAMP_REMINDERS_UI:\`1\`});`;

describe("what a run is asked to build", () => {
  it("has the screens only in a rehearsal of a branch with the box ticked", () => {
    assert.deepEqual(asked(TRIAL), { on: true, error: null });
    assert.deepEqual(asked(REHEARSAL), { on: false, error: null });
    assert.deepEqual(asked(RELEASE), { on: false, error: null });
    assert.deepEqual(asked({}), { on: false, error: null });
  });

  it("fails with the box ticked for a release, or for a tag", () => {
    assert.match(asked({ ...TRIAL, REHEARSAL: "false" }).error, /only for a rehearsal: no release/);
    assert.match(asked({ REMINDERS: "true" }).error, /only for a rehearsal: no release/);
    assert.match(asked({ ...TRIAL, GITHUB_REF_TYPE: "tag" }).error, /not of a release's tag/);
  });
});

describe("what was built", () => {
  it("tells a page with the switch set from one that only looks at it", () => {
    assert.equal(isSet(ON), true);
    assert.equal(isSet(OFF), false);
    for (const set of ['{VITE_PAGELAMP_REMINDERS_UI:"1"}', '{"VITE_PAGELAMP_REMINDERS_UI": "1"}', "{'VITE_PAGELAMP_REMINDERS_UI':''}"]) {
      assert.equal(isSet(set), true, set);
    }
  });

  it("must have the screens in such a test build, and in nothing else", () => {
    assert.equal(built(page(ON), TRIAL), null);
    assert.equal(built(page(OFF), REHEARSAL), null);
    assert.equal(built(page(OFF), RELEASE), null);
    assert.match(built(page(OFF), TRIAL), /wouldn't show the reminders screens/);
    for (const env of [REHEARSAL, RELEASE, {}]) assert.match(built(page(ON), env), /Nobody asked for them here/);
  });

  it("is an error when there is no page to look at", () => {
    for (const env of [TRIAL, REHEARSAL, RELEASE]) assert.match(built(page(null), env), /no built page/);
    assert.throws(() => built(join(tmpdir(), "reminders-build-not-there"), RELEASE), /ENOENT/);
  });

  it("is an error too when the box was ticked wrongly, whatever was built", () => {
    assert.match(built(page(OFF), { ...TRIAL, REHEARSAL: "false" }), /only for a rehearsal/);
  });
});

describe("the command", () => {
  it("says which kind of run it is, and fails with GitHub's mark", () => {
    const run = (args, env) => {
      const lines = [];
      return { code: main(args, env, (line) => lines.push(line)), said: lines.join("\n") };
    };
    assert.deepEqual(run(["asked"], TRIAL), { code: 0, said: "Reminders screens: ON. A test build for a trial; the names of its app files say rehearsal-reminders." });
    assert.deepEqual(run(["asked"], RELEASE), { code: 0, said: "Reminders screens: off, as in every release so far." });
    const wrong = run(["asked"], { ...TRIAL, REHEARSAL: "false" });
    assert.equal(wrong.code, 1);
    assert.match(wrong.said, /^::error::/);
    assert.equal(run(["built", page(ON)], RELEASE).code, 1);
    assert.equal(run(["built", page(ON)], TRIAL).code, 0);
    for (const args of [[], ["built"], ["asked", "x"], ["built", "a", "b"], ["other"]]) assert.equal(run(args, TRIAL).code, 2, args.join(" "));
  });
});

describe("how the workflow uses it", () => {
  const github = fileURLToPath(new URL("..", import.meta.url));
  const code = (path) => readFileSync(join(github, path), "utf8").split(/\r?\n/).filter((line) => !/^\s*#/.test(line)).map((line) => line.trim());
  const release = code("workflows/release.yml");

  it("sets the variable right before each app build, only for a rehearsal with the box, and looks right after", () => {
    const builds = release.flatMap((line, i) => (line.startsWith("pnpm tauri build ") ? [i] : []));
    assert.equal(builds.length, 3, "the Linux, macOS and Windows apps");
    for (const i of builds) {
      const sets = release[i - 1];
      assert.match(sets, /VITE_PAGELAMP_REMINDERS_UI ?= ?'?1'?/);
      assert.match(sets, /REHEARSAL\b.*true.*(&&|-and).*REMINDERS\b.*true/);
      assert.equal(release[i + 2], "run: node .github/scripts/reminders-build.mjs built apps/desktop/dist");
    }
    assert.equal(release.filter((line) => line.includes("VITE_PAGELAMP_REMINDERS_UI")).length, 3, "set nowhere else");
  });

  it("asks before anything is built, and no other workflow knows the variable", () => {
    const at = release.indexOf("run: node .github/scripts/reminders-build.mjs asked");
    assert.ok(at > release.indexOf("preflight:") && at < release.indexOf("deny:"));
    for (const name of readdirSync(join(github, "workflows")).filter((n) => n !== "release.yml")) {
      assert.equal(code(`workflows/${name}`).some((line) => line.includes("VITE_PAGELAMP_REMINDERS_UI")), false, name);
    }
  });

  it("names the app files of such a run after it", () => {
    // Every other name of a rehearsal's file comes from REHEARSAL_NAME. The command line has no
    // such switch, so its archives keep their name.
    const fixed = release.filter((line) => line.includes("-rehearsal-"));
    assert.equal(fixed.length, 2);
    for (const line of fixed) assert.match(line, /^\$?name ?= ?"pagelamp-rehearsal-/);
    const named = release.filter((line) => line.includes("REHEARSAL_NAME"));
    assert.equal(named.length, 7, named.join("\n"));
    assert.ok(release.includes("REHEARSAL_NAME: ${{ inputs.reminders && 'rehearsal-reminders' || 'rehearsal' }}"));
    // The test channel's files: update-channels.sh knows both names.
    assert.ok(release.some((line) => line.startsWith("name: updater-test-${{ inputs.reminders && 'reminders-' || '' }}")));
    const channels = code("scripts/update-channels.sh");
    for (const name of ["updater-test-$sha-attempt", "updater-test-reminders-$sha-attempt"]) assert.ok(channels.some((line) => line.startsWith(`"${name}"*)`)), name);
  });
});
