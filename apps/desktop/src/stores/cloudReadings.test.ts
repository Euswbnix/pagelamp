import { act, renderHook } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { useCloudReading, useCloudReadings } from "./cloudReadings";

const { started, ended, forget } = useCloudReadings.getState();

describe("the cloud readings under way", () => {
  it("is told for each course, until its last run ends", () => {
    const a = renderHook(() => useCloudReading("a"));
    const b = renderHook(() => useCloudReading("b"));
    expect(a.result.current).toBeNull();
    act(() => {
      started("run-1", "a");
      started("run-2", "a");
      started("run-3", "b");
    });
    expect([a.result.current, b.result.current]).toEqual(["running", "running"]);
    act(() => {
      ended("run-1");
      ended("run-3");
    });
    expect([a.result.current, b.result.current]).toEqual(["running", null]);
    act(() => ended("run-2"));
    expect(a.result.current).toBeNull();
  });

  it("keeps that one was cut short until it is said, or another starts", () => {
    const { result } = renderHook(() => useCloudReading("a"));
    act(() => {
      started("run-1", "a");
      ended("run-1", true);
    });
    expect(result.current).toBe("cut_short");
    // The same run again: how it ended stays.
    act(() => ended("run-1"));
    expect(result.current).toBe("cut_short");
    act(() => forget("a"));
    expect(result.current).toBeNull();

    act(() => {
      started("run-2", "a");
      ended("run-2", true);
      started("run-3", "a");
    });
    expect(result.current).toBe("running");
    act(() => ended("run-3"));
    expect(result.current).toBeNull();
  });

  it("knows nothing of a run that never started", () => {
    const { result } = renderHook(() => useCloudReading("a"));
    act(() => ended("run-9", true));
    expect(result.current).toBeNull();
  });
});
