import { CircleAlert, KeyRound } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { useStatus } from "@/api/queries";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { paths } from "@/lib/routes";
import { sourceErrors } from "@/lib/sourceErrors";

/**
 * Warns when the source this course comes from failed its last sync. An expired Canvas token
 * gets its own wording, since replacing the token is the fix. One that waits for the student's answer
 * to the keychain says so on Courses and on Sources & sync.
 */
export function SourceAlert({ sourceId }: { sourceId: string }) {
  const { t } = useTranslation("course");
  const { t: tc } = useTranslation();
  const kind = sourceErrors(useStatus().data).get(sourceId);
  if (!kind) return null;

  const expired = kind === "auth_expired_or_revoked";
  const Icon = expired ? KeyRound : CircleAlert;
  return (
    // role="status": shown on every visit, so it must not interrupt like role="alert".
    <Alert role="status" variant={expired ? "destructive" : "default"} className="mt-4">
      <Icon aria-hidden />
      <AlertTitle>
        {expired
          ? t("sourceAlert.expiredTitle")
          : kind === "other"
            ? t("sourceAlert.failedTitleGeneric")
            : t("sourceAlert.failedTitle", { reason: tc(`sourceError.${kind}`) })}
      </AlertTitle>
      <AlertDescription>
        <p>
          {expired ? t("sourceAlert.expiredBody") : t("sourceAlert.failedBody")}{" "}
          <Link to={paths.sources}>{t("sourceAlert.action")}</Link>
        </p>
      </AlertDescription>
    </Alert>
  );
}
