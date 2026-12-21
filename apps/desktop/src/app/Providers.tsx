import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import { I18nextProvider } from "react-i18next";
import type { PageLampApi } from "@/api/client";
import { ApiProvider } from "@/api/context";
import { isApiError } from "@/api/errors";
import { Toaster } from "@/components/ui/sonner";
import { TooltipProvider } from "@/components/ui/tooltip";
import i18n from "@/i18n";
import { useAppearance } from "./useAppearance";
import { usePreferences } from "./usePreferences";

/**
 * Every call goes to the backend on this computer, so none waits for the internet. By default the
 * library holds reads and saves back while the computer is offline, and loses the held ones when
 * the app quits; in the tray, where a held read goes on only once the window is visible, the status
 * poll would stop, and with it everything that waits for a sync elsewhere to end. What does need
 * the internet (a sync, an update check) fails with its own message.
 */
const networkMode = "always";

export function createQueryClient() {
  return new QueryClient({
    defaultOptions: {
      mutations: { networkMode },
      queries: {
        networkMode,
        // Local data: no need to hammer the backend when the window regains focus.
        refetchOnWindowFocus: false,
        // One retry for transient failures. "Not found" and "invalid" won't change, so show them
        // right away.
        retry: (failures, error) =>
          !isApiError(error, "not_found") && !isApiError(error, "invalid") && failures < 1,
        staleTime: 30_000,
      },
    },
  });
}

function PreferencesSync() {
  usePreferences();
  useAppearance();
  return null;
}

/** Every context the screens need. Tests use the same component with a mock API. */
export function Providers({
  api,
  queryClient,
  children,
}: {
  api: PageLampApi;
  queryClient?: QueryClient;
  children: ReactNode;
}) {
  const [client] = useState(() => queryClient ?? createQueryClient());
  return (
    <I18nextProvider i18n={i18n}>
      <ApiProvider api={api}>
        <QueryClientProvider client={client}>
          <TooltipProvider>
            <PreferencesSync />
            {children}
            <Toaster position="bottom-right" />
          </TooltipProvider>
        </QueryClientProvider>
      </ApiProvider>
    </I18nextProvider>
  );
}
