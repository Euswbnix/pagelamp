import { describe, expect, it } from "vitest";
import { WHATS_NEW_TOPICS } from "@/features/updates/whatsNewTopics";
import { compareVersions, releaseOf, topicsSince, WHATS_NEW, whatsNewSince } from "./whatsNew";

describe("mock What's new", () => {
  it("orders versions like semver, pre-releases first", () => {
    const sorted = ["0.3.0", "0.3.0-beta.1", "0.3.0-alpha.10", "0.3.0-alpha.2", "0.2.9"].sort(
      compareVersions,
    );
    expect(sorted).toEqual(["0.2.9", "0.3.0-alpha.2", "0.3.0-alpha.10", "0.3.0-beta.1", "0.3.0"]);
  });

  it("gives an upgrader the topics after their version, and one from 0.1 everything", () => {
    const since = (version: string | null) => topicsSince(version, "0.3.0-beta.2");
    expect(since("0.3.0-alpha.1")).toEqual([
      "course_removal",
      "term_dates",
      "syllabus_reading",
      "deadlines",
      "ai_writing",
      "reminders",
    ]);
    expect(since("0.3.0-alpha.3")).toEqual(["deadlines", "ai_writing", "reminders"]);
    expect(since("0.3.0-beta.1")).toEqual(["reminders"]);
    expect(since("0.3.0-beta.2")).toEqual([]);
    expect(since(null)).toEqual([
      "update_check",
      "course_weeks",
      "auto_sync",
      "canvas_coverage",
      "course_removal",
      "term_dates",
      "syllabus_reading",
      "deadlines",
      "ai_writing",
      "reminders",
    ]);
  });

  it("keeps the topics of a later release for that release", () => {
    expect(whatsNewSince("0.3.0-alpha.3", "0.3.0-alpha.4")).toBeNull();
    expect(topicsSince("0.3.0-alpha.2", "0.3.0-alpha.4")).toEqual(["syllabus_reading"]);
    expect(topicsSince("0.3.0-alpha.4", "0.3.0-beta.1")).toEqual(["deadlines", "ai_writing"]);
  });

  it("counts a test build as the release it is built for", () => {
    expect(releaseOf("0.3.0-alpha.3.1")).toBe("0.3.0-alpha.4");
    expect(releaseOf("0.3.0-beta.0.1")).toBe("0.3.0-beta.1");
    expect(releaseOf("0.3.0-beta.1")).toBe("0.3.0-beta.1");
    expect(releaseOf("0.3.0")).toBe("0.3.0");
    expect(topicsSince("0.3.0-alpha.3", "0.3.0-alpha.3.1")).toEqual([]);
    expect(topicsSince("0.3.0-alpha.3", "0.3.0-beta.0.1")).toEqual(["deadlines", "ai_writing"]);
  });

  it("mirrors the facade: one row per WhatsNewTopic", () => {
    expect(WHATS_NEW.map(([topic]) => topic).sort()).toEqual([...WHATS_NEW_TOPICS].sort());
  });
});
