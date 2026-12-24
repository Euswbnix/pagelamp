import { afterEach, describe, expect, it, vi } from "vitest";
import { calendarDayDiff, formatDateTime, formatIsoDate, formatRelative, todayIso } from "./format";

const now = new Date(2026, 8, 25, 12, 0, 0); // Fri 25 Sep 2026, local time

describe("format helpers", () => {
  it("counts calendar days, not 24h periods", () => {
    expect(calendarDayDiff(new Date(2026, 8, 26, 0, 30).toISOString(), now)).toBe(1);
    expect(calendarDayDiff(new Date(2026, 8, 25, 23, 59).toISOString(), now)).toBe(0);
    expect(calendarDayDiff(new Date(2026, 8, 23, 9, 0).toISOString(), now)).toBe(-2);
  });

  it("formats relative times in the UI language", () => {
    const twoHoursAgo = new Date(now.getTime() - 2 * 3600_000).toISOString();
    expect(formatRelative(twoHoursAgo, "en", now)).toBe("2 hours ago");
    expect(formatRelative(twoHoursAgo, "zh-CN", now)).toBe("2小时前");
    const tomorrow = new Date(2026, 8, 26, 18, 0).toISOString();
    expect(formatRelative(tomorrow, "en", now)).toBe("tomorrow");
  });

  it("formats calendar dates without a timezone shift", () => {
    expect(formatIsoDate("2026-09-08", "en")).toBe("Sep 8, 2026");
    expect(todayIso(now)).toBe("2026-09-25");
  });
});

describe("the formatters", () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  // Each takes memory that the web view gives back late (format.ts).
  it("are made once a minute for a page of rows, not for every row", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date(2026, 8, 25, 12, 0, 10));
    const made = [vi.spyOn(Intl, "DateTimeFormat"), vi.spyOn(Intl, "RelativeTimeFormat")];
    const count = () => made.reduce((n, spy) => n + spy.mock.calls.length, 0);
    const page = () => {
      for (let row = 0; row < 50; row++) {
        const due = new Date(2026, 8, 26, 12, row).toISOString();
        expect(formatDateTime(due, "en")).toMatch(/Sat, Sep 26.*12:/);
        expect(formatRelative(due, "en", now)).toBe("tomorrow");
      }
    };
    page();
    page();
    expect(count()).toBe(2);
    // Another language has its own.
    expect(formatDateTime(now.toISOString(), "zh-CN")).toMatch(/9月25日/);
    expect(count()).toBe(3);
    // A minute later the computer may be in another time zone.
    vi.setSystemTime(new Date(2026, 8, 25, 12, 1, 10));
    page();
    expect(count()).toBe(5);
  });
});
