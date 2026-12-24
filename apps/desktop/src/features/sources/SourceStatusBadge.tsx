import { CircleAlert, CircleCheck, CircleDashed, KeyRound, LoaderCircle } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { SourceRecord } from "@/api/types";
import { Badge } from "@/components/ui/badge";

/**
 * Source status as icon + text (never colour alone): Syncing / waiting for the student / error
 * kind / New / OK.
 */
export function SourceStatusBadge({
  source,
  syncing,
  waits,
}: {
  source: SourceRecord;
  syncing: boolean;
  /** The keychain asks the student before PageLamp may read its token or address. */
  waits: boolean;
}) {
  const { t } = useTranslation("sources");
  const { t: tc } = useTranslation();

  let content = (
    <>
      <CircleCheck className="text-success" aria-hidden />
      {t("status.ok")}
    </>
  );
  let variant: "outline" | "secondary" | "destructive" = "outline";

  if (syncing) {
    variant = "secondary";
    content = (
      <>
        <LoaderCircle className="animate-spin" aria-hidden />
        {t("status.syncing")}
      </>
    );
  } else if (waits) {
    content = (
      <>
        <KeyRound className="text-warning" aria-hidden />
        {t("status.waiting")}
      </>
    );
  } else if (source.last_error_kind) {
    variant = "destructive";
    content = (
      <>
        <CircleAlert aria-hidden />
        {tc(`sourceError.${source.last_error_kind}`)}
      </>
    );
  } else if (!source.last_synced_at) {
    content = (
      <>
        <CircleDashed className="text-muted-foreground" aria-hidden />
        {t("status.new")}
      </>
    );
  }

  return (
    <Badge variant={variant}>
      <span className="sr-only">{t("status.label")}: </span>
      {content}
    </Badge>
  );
}
