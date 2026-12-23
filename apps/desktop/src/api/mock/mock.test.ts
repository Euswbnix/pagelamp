import { describe, expect, it } from "vitest";
import type { SyncEvent } from "../types";
import { createMockApi } from ".";

const fast = { latencyMs: 0, syncStepMs: 0 };

describe("mock API", () => {
  it("serves the synthetic demo courses, hidden ones included", async () => {
    const api = createMockApi(fast);
    const courses = await api.listCourses();
    expect(courses.map((c) => c.course.code)).toEqual(["DEMO101", "DEMO205", "DEMO310", "DEMO099"]);
    expect(courses.find((c) => c.course.code === "DEMO099")?.course.hidden).toBe(true);
  });

  it("ticks a deadline done like the facade: what Canvas says stays, classes can't be ticked", async () => {
    const api = createMockApi(fast);
    const listed = await api.listDeadlines(null, 21, 0);
    const deadline = listed.find((d) => d.kind !== "class_event" && !d.done);
    if (!deadline) throw new Error("the demo has an open deadline");
    const before = (await api.listCourses()).find((c) => c.course.id === deadline.course_id);

    const ticked = await api.setDeadlineDone(deadline.id, true);
    expect(ticked.done?.by).toBe("student");
    expect(ticked.done?.at).toBeTruthy();
    const after = (await api.listCourses()).find((c) => c.course.id === deadline.course_id);
    expect(after?.counts.upcoming_deadlines).toBe((before?.counts.upcoming_deadlines ?? 0) - 1);
    expect(after?.next_deadline?.id).not.toBe(deadline.id);
    const again = await api.listDeadlines(null, 21, 0);
    expect(again.find((d) => d.id === deadline.id)?.done?.by).toBe("student");

    expect((await api.setDeadlineDone(deadline.id, false)).done ?? null).toBeNull();
    const notFound = await api.setDeadlineDone("demo/none", true).catch((e) => e);
    expect(notFound.kind).toBe("not_found");
    const lecture = listed.find((d) => d.kind === "class_event");
    if (!lecture) throw new Error("the demo has a class in the next 21 days");
    const invalid = await api.setDeadlineDone(lecture.id, true).catch((e) => e);
    expect(invalid.kind).toBe("invalid");

    // The demo's row that Canvas says is done: "not done" hides that, "done" follows Canvas again.
    const submitted = listed.find((d) => d.done?.by === "submitted");
    if (!submitted) throw new Error("the demo has a deadline handed in on Canvas");
    expect((await api.setDeadlineDone(submitted.id, false)).done ?? null).toBeNull();
    expect((await api.setDeadlineDone(submitted.id, true)).done).toEqual({ by: "submitted" });
  });

  it("rejects expired Canvas tokens with kind auth and never echoes the token", async () => {
    const api = createMockApi(fast);
    const token = "expired-token-1234567890";
    const error = await api.addCanvasSource("https://canvas.example.edu", token).catch((e) => e);
    expect(error.kind).toBe("auth");
    expect(error.message).not.toContain(token);
  });

  it("refuses Canvas addresses like the backend, in the same order, without echoing them", async () => {
    const api = createMockApi({ ...fast, scenario: "empty" });
    const token = "demo-token-0001";
    const notCanvas =
      "That is not a Canvas address. Enter just the address, like https://lms.example.edu";
    const notAddresses = [
      "7~AbCdEfGhIjKl", // a token pasted into the address field
      "7~AbCd/courses/1", // token-shaped wins over "page link"
      "canvas", // a single word
      "7",
      "canvas.", // still one word
      "https://7:8443", // one word with a port
      "7/courses/1", // one word wins over "page link"
      "https://canvas/courses/1",
      "http://canvas.demo.test", // not https
      "https://student:secret@canvas.demo.test",
    ];
    const pageLinks = ["https://canvas.demo.test/courses/1", "canvas.demo.test/?login=1"];
    // In parallel: the mock takes 500 ms per Canvas check.
    await Promise.all([
      ...notAddresses.map((input) =>
        expect(api.addCanvasSource(input, token), input).rejects.toMatchObject({
          kind: "invalid",
          message: notCanvas,
        }),
      ),
      ...pageLinks.map((input) =>
        expect(api.addCanvasSource(input, token), input).rejects.toMatchObject({
          kind: "invalid",
          message:
            "That is a link to a page, not a Canvas address. Enter just the address, like https://canvas.demo.test",
        }),
      ),
    ]);
    await expect(api.addCanvasSource("canvas.demo.test/", token)).resolves.toMatchObject({
      kind: "canvas",
    });
  });

  it("streams sync events and reports failed sources without throwing", async () => {
    const api = createMockApi({ ...fast, scenario: "expired" });
    const events: SyncEvent[] = [];
    const summary = await api.syncAll({}, (e) => events.push(e));
    expect(summary.ok).toBe(false);
    expect(events.at(0)?.type).toBe("source_started");
    const canvas = summary.results.find((r) => r.kind === "canvas");
    expect(canvas?.error_kind).toBe("auth_expired_or_revoked");
  });

  it("refuses to sync while another process holds the lock", async () => {
    const api = createMockApi({ ...fast, scenario: "busy" });
    await expect(api.syncAll({}, () => {})).rejects.toMatchObject({ kind: "busy" });
  });

  it("replacing an expired token clears the source error", async () => {
    const api = createMockApi({ ...fast, scenario: "expired" });
    const source = await api.updateSourceSecret("canvas:canvas.demo.test", "a-fresh-valid-token");
    expect(source.last_error_kind).toBeNull();
  });

  it("returns week materials with available weeks for the switcher", async () => {
    const api = createMockApi(fast);
    const week = await api.weekMaterials("folder:demo-courses/course/DEMO101");
    expect(week.week).toBe(4);
    expect(week.available_weeks).toEqual([1, 2, 3, 4]);
  });

  it("computes AI access to materials like the facade and keeps the switch under 'No AI'", async () => {
    const api = createMockApi(fast);
    const id = "folder:demo-courses/course/DEMO101";
    const find = async () => (await api.listCourses()).find((c) => c.course.id === id);

    expect((await find())?.ai_materials).toBe("readable");

    await api.setCourseAiAccess(id, false);
    let row = await find();
    expect(row?.ai_materials).toBe("turned_off");
    expect(row?.counts.indexed_materials).toBe(0);

    await api.setCoursePolicy(id, "prohibited", null);
    expect((await find())?.ai_materials).toBe("withheld_by_policy");

    // Switch turned back on while "No AI": still withheld, and the stored value is kept.
    await api.setCourseAiAccess(id, true);
    row = await find();
    expect(row?.ai_materials).toBe("withheld_by_policy");
    expect(row?.course.ai_access).toBe(true);

    await api.setCoursePolicy(id, "learning_aid", null);
    expect((await find())?.ai_materials).toBe("readable");
  });

  it("falls back to the synced term when the student clears their override", async () => {
    const api = createMockApi(fast);
    const id = "folder:demo-courses/course/DEMO101";
    const before = (await api.courseOverview(id)).course;
    expect(before.term_source).toBe("synced");

    await api.setCourseTerm(id, "2026-09-01", null);
    expect((await api.courseOverview(id)).course.term_source).toBe("user");

    await api.setCourseTerm(id, null, null);
    const after = (await api.courseOverview(id)).course;
    expect(after.term_source).toBe("synced");
    expect(after.term_start).toBe(before.term_start);
  });

  it("downloads Canvas course files only, and only when asked", async () => {
    const api = createMockApi(fast);
    const folder = "folder:demo-courses/course/DEMO101";
    const canvas = "canvas:canvas.demo.test/course/205";
    await expect(api.downloadCourseFiles(folder, () => {})).rejects.toMatchObject({
      kind: "invalid",
    });
    const before = (await api.weekMaterials(canvas, 4)).materials;
    expect(before.some((m) => m.text_status === "not_downloaded")).toBe(true);

    const result = await api.downloadCourseFiles(canvas, () => {});
    expect(result.files_downloaded).toBe(1);
    const after = (await api.weekMaterials(canvas, 4)).materials;
    // Everything downloadable is downloaded; a too-large file stays, explained in a warning.
    const left = after.filter((m) => m.text_status === "not_downloaded");
    expect(left.map((m) => m.download_blocked)).toEqual(["too_large"]);
    expect(result.warnings).toEqual([
      "DEMO205: Unit C lecture recording skipped (larger than the download limit)",
    ]);
  });
});
