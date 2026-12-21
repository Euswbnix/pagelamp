import { act, renderHook } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { createQueryClient, Providers } from "@/app/Providers";
import { DEMO101, DEMO205 } from "@/features/course/testing";
import { useCostEstimate } from "./ai-queries";
import { createMockApi } from "./mock";

beforeEach(() => {
  vi.useFakeTimers();
});
afterEach(() => {
  vi.useRealTimers();
});

it("asks for the first estimate at once, and waits only while the request changes", async () => {
  const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "ai-key" });
  const ask = vi.spyOn(api, "estimateGeneration");
  const queryClient = createQueryClient();
  const wrapper = ({ children }: { children: ReactNode }) => (
    <Providers api={api} queryClient={queryClient}>
      {children}
    </Providers>
  );
  const { result, rerender } = renderHook(
    (courses: string[]) =>
      useCostEstimate(courses.length > 0 ? { feature: "course_calendar", courses } : null),
    { wrapper, initialProps: [] as string[] },
  );
  await act(() => vi.advanceTimersByTimeAsync(1000));
  expect(ask).not.toHaveBeenCalled();

  rerender([DEMO101]);
  expect(ask).toHaveBeenCalledTimes(1);
  await act(() => vi.advanceTimersByTimeAsync(300));
  expect(result.current.data).toBeDefined();
  expect(ask).toHaveBeenCalledTimes(1);

  rerender([DEMO101, DEMO205]);
  await act(() => vi.advanceTimersByTimeAsync(299));
  expect(ask).toHaveBeenCalledTimes(1);
  await act(() => vi.advanceTimersByTimeAsync(1));
  expect(ask).toHaveBeenCalledTimes(2);
});
