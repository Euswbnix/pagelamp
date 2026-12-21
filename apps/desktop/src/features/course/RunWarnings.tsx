import { useTranslation } from "react-i18next";

// Warnings listed in a toast; the rest are summed up as "…and N more".
const SHOWN_WARNINGS = 3;

/**
 * What a download's run warned of (a file that was too large, locked…), under its toast. The
 * facade writes them, in English.
 */
export function RunWarnings({ warnings }: { warnings: string[] }) {
  const { t } = useTranslation("course");
  return (
    <ul className="mt-1 space-y-0.5">
      {warnings.slice(0, SHOWN_WARNINGS).map((warning) => (
        <li key={warning} lang="en">
          {warning}
        </li>
      ))}
      {warnings.length > SHOWN_WARNINGS ? (
        <li>{t("download.moreWarnings", { count: warnings.length - SHOWN_WARNINGS })}</li>
      ) : null}
    </ul>
  );
}
