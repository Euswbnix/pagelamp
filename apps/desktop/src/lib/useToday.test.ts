import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useToday } from "./useToday";

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

function reader() {
  let drawn = 0;
  const hook = renderHook(() => {
    drawn += 1;
    return useToday();
  });
  return { ...hook, drawn: () => drawn };
}

describe("useToday", () => {
  it("moves to the next date within a minute of midnight, and draws nothing before", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date(2026, 8, 25, 22, 59, 50));
    const { result, drawn, unmount } = reader();
    act(() => vi.advanceTimersByTime(60 * 60_000));
    expect(result.current).toBe("2026-09-25");
    expect(drawn()).toBe(1);
    act(() => vi.advanceTimersByTime(60_000));
    expect(result.current).toBe("2026-09-26");
    expect(drawn()).toBe(2);
    unmount();
  });

  it("is right a minute after a sleep over midnight, in which no timer moved", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date(2026, 8, 25, 21, 0));
    const { result, unmount } = reader();
    // The clock alone goes on: what the page's timers have waited so far counts no hour of it.
    vi.setSystemTime(new Date(2026, 8, 26, 8, 0));
    act(() => vi.advanceTimersByTime(60_000));
    expect(result.current).toBe("2026-09-26");
    unmount();
  });

  it("is right at once as the window comes back after days in the tray", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date(2026, 8, 25, 21, 0));
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
    const { result, unmount } = reader();
    vi.setSystemTime(new Date(2026, 8, 28, 9, 0));
    hidden.mockReturnValue(false);
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(result.current).toBe("2026-09-28");
    unmount();
  });
});
