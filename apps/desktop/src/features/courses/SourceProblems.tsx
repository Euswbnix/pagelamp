import { CircleAlert, KeyRound, RefreshCw } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { useKeychainWords, useStatus } from "@/api/queries";
import type { SourceRecord } from "@/api/types";
import { Button } from "@/components/ui/button";
import { paths } from "@/lib/routes";
import { useStartSync, useSyncActivity } from "@/stores/sync";
import { Notice } from "./parts/Notice";

/**
 * One notice per source whose last sync failed, so stale courses are explained. An expired
 * or revoked secret gets its own wording (Canvas tokens expire; the limit varies by school).
 * One that an automatic sync left out because the keychain would have asked the student says so,
 * with the sync that asks them.
 */
export function SourceProblems() {
  const status = useStatus();
  const waiting = new Set(status.data?.waits_for_keychain ?? []);
  const shown = (status.data?.sources ?? []).filter((s) => waiting.has(s.id) || s.last_error_kind);
  if (shown.length === 0) return null;
  return (
    <div className="mb-6 space-y-2">
      {shown.map((source) =>
        waiting.has(source.id) ? (
          <WaitingSource key={source.id} source={source} />
        ) : (
          <SourceProblem key={source.id} source={source} />
        ),
      )}
    </div>
  );
}

function WaitingSource({ source }: { source: SourceRecord }) {
  const { t } = useTranslation("courses");
  const startSync = useStartSync();
  const { busy } = useSyncActivity();
  const keychainWords = useKeychainWords();
  return (
    <Notice
      icon={<KeyRound className="size-4 text-warning" aria-hidden />}
      title={t("problems.waitsTitle", { source: source.label })}
      action={
        <Button
          size="sm"
          variant="outline"
          onClick={() => {
            if (!busy) void startSync(source.id);
          }}
          aria-disabled={busy || undefined}
          className="aria-disabled:opacity-50"
          aria-label={t("problems.waitsSyncFor", { source: source.label })}
        >
          <RefreshCw aria-hidden />
          {t("problems.waitsSync")}
        </Button>
      }
    >
      {t("problems.waits", keychainWords)}
    </Notice>
  );
}

function SourceProblem({ source }: { source: SourceRecord }) {
  const { t } = useTranslation("courses");
  const { t: tc } = useTranslation();
  const kind = source.last_error_kind ?? "other";
  const expired = kind === "auth_expired_or_revoked";

  let title: string;
  let body: string;
  let action: string;
  if (expired && source.kind === "canvas") {
    title = t("problems.tokenExpiredTitle", { source: source.label });
    body = t("problems.tokenExpired");
    action = t("problems.replaceToken");
  } else if (expired && source.kind === "ical") {
    title = t("problems.feedRejectedTitle", { source: source.label });
    body = t("problems.feedRejected");
    action = t("problems.replaceFeed");
  } else {
    // "other" has no useful reason to name ("…couldn't sync: Error"), so leave it out.
    title =
      kind === "other"
        ? t("problems.failedTitleGeneric", { source: source.label })
        : t("problems.failedTitle", { source: source.label, reason: tc(`sourceError.${kind}`) });
    body = t("problems.failed");
    action = t("problems.open");
  }

  return (
    <Notice
      icon={
        expired ? (
          <KeyRound className="size-4 text-warning" aria-hidden />
        ) : (
          <CircleAlert className="size-4 text-warning" aria-hidden />
        )
      }
      title={title}
      action={
        <Button asChild size="sm" variant="outline">
          <Link to={paths.sources}>{action}</Link>
        </Button>
      }
    >
      {body}
    </Notice>
  );
}
