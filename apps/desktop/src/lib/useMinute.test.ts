import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useMinute } from "./useMinute";

afterEach(() => {
  vi.useRealTimers();
});

describe("useMinute", () => {
  it("moves on with the clock while something reads it, and stops when nothing does", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date(2026, 9, 5, 9, 0, 30));
    const first = renderHook(() => useMinute());
    const second = renderHook(() => useMinute());
    const start = first.result.current;
    expect(second.result.current).toBe(start);

    act(() => vi.advanceTimersByTime(60_000));
    expect(first.result.current).toBe(start + 1);
    expect(second.result.current).toBe(start + 1);

    const stopped = vi.spyOn(globalThis, "clearInterval");
    first.unmount();
    expect(stopped).not.toHaveBeenCalled();
    second.unmount();
    expect(stopped).toHaveBeenCalledTimes(1);

    // A later reader starts from the present, not from where the last one stopped.
    vi.setSystemTime(new Date(2026, 9, 5, 10, 0, 30));
    const third = renderHook(() => useMinute());
    expect(third.result.current).toBe(start + 60);
    third.unmount();
  });

  it("rests while the window is hidden, and is right as it comes back", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date(2026, 9, 5, 9, 0, 30));
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(false);
    let drawn = 0;
    const reader = renderHook(() => {
      drawn += 1;
      return useMinute();
    });
    const start = reader.result.current;
    hidden.mockReturnValue(true);
    const before = drawn;
    act(() => vi.advanceTimersByTime(3 * 60 * 60_000));
    expect(drawn).toBe(before);
    hidden.mockReturnValue(false);
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(reader.result.current).toBe(start + 180);
    act(() => vi.advanceTimersByTime(60_000));
    expect(reader.result.current).toBe(start + 181);
    reader.unmount();
    hidden.mockRestore();
  });
});
