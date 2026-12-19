// Render a route of the real app against a fresh mock API — the standard way to test screens.
//
//   const { user, api } = renderRoute("/courses");
//   expect(await screen.findByText("DEMO101")).toBeInTheDocument();
//
// Clipboard: userEvent.setup() installs its own navigator.clipboard stub, replacing the vi.fn
// from test/setup.ts. Assert copies with `await navigator.clipboard.readText()`, or
// `vi.spyOn(navigator.clipboard, "writeText")` AFTER calling renderRoute.

import type { QueryClient } from "@tanstack/react-query";
import { render } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { ReactElement } from "react";
import { createMemoryRouter, RouterProvider } from "react-router";
import type { PageLampApi } from "@/api/client";
import { createMockApi, type MockOptions } from "@/api/mock";
import { createQueryClient, Providers } from "@/app/Providers";
import { routes } from "@/app/router";

export interface RenderRouteOptions extends MockOptions {
  /** Use this API instead of a new mock (e.g. a mock wrapped with vi.fn spies). */
  api?: PageLampApi;
  /** The app's own client, for a test of what is read again and when. */
  queryClient?: QueryClient;
}

/** The app's own client, but failures show at once and every mount reads again. */
function testQueryClient() {
  const client = createQueryClient();
  const { queries, ...rest } = client.getDefaultOptions();
  client.setDefaultOptions({
    ...rest,
    queries: { ...queries, retry: false, staleTime: 0, gcTime: Number.POSITIVE_INFINITY },
  });
  return client;
}

export function renderRoute(path: string, options: RenderRouteOptions = {}) {
  const api = options.api ?? createMockApi({ latencyMs: 0, syncStepMs: 0, ...options });
  const queryClient = options.queryClient ?? testQueryClient();
  const router = createMemoryRouter(routes, { initialEntries: [path] });
  const user = userEvent.setup();
  const result = render(
    <Providers api={api} queryClient={queryClient}>
      <RouterProvider router={router} />
    </Providers>,
  );
  return { ...result, api, router, user, queryClient };
}

/**
 * Render one component (not a route) with every provider and a router around it — for
 * components no screen uses yet, e.g. the M1 AI building blocks.
 */
export function renderWithProviders(ui: ReactElement, options: RenderRouteOptions = {}) {
  const api = options.api ?? createMockApi({ latencyMs: 0, syncStepMs: 0, ...options });
  const queryClient = options.queryClient ?? testQueryClient();
  const router = createMemoryRouter([{ path: "*", element: ui }], { initialEntries: ["/"] });
  const user = userEvent.setup();
  const result = render(
    <Providers api={api} queryClient={queryClient}>
      <RouterProvider router={router} />
    </Providers>,
  );
  return { ...result, api, router, user, queryClient };
}
