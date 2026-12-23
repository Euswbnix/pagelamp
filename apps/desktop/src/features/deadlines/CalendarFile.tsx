import { CalendarArrowDown } from "lucide-react";
import { type ReactNode, useState } from "react";
import { useTranslation } from "react-i18next";
import { useExportCalendar } from "@/api/queries";
import type { CalendarExport } from "@/api/types";
import { ErrorState } from "@/components/common/ErrorState";
import { Button } from "@/components/ui/button";
import { formatList } from "@/lib/format";

/**
 * "Save as calendar file…": the system asks where, then a line says what is in the file. The
 * deadlines of a calendar feed are left out at first: the student's calendar has them already.
 */
export function CalendarFile({
  children,
}: {
  children: (parts: { button: ReactNode; result: ReactNode }) => ReactNode;
}) {
  const { t, i18n } = useTranslation("deadlines");
  const save = useExportCalendar();
  /** The last file that was saved: closing the dialog of another save doesn't undo it. */
  const [saved, setSaved] = useState<CalendarExport | null>(null);
  const run = (withFeed: boolean) =>
    save.mutate(
      { locale: i18n.language, include_feed_entries: withFeed },
      { onSuccess: (file) => file && setSaved(file) },
    );

  const button = (
    <Button variant="outline" size="sm" disabled={save.isPending} onClick={() => run(false)}>
      <CalendarArrowDown aria-hidden />
      {save.isPending ? t("export.saving") : t("export.button")}
    </Button>
  );
  const result = save.isError ? (
    <ErrorState
      error={save.error}
      title={t("export.errorTitle")}
      onRetry={() => run(save.variables?.include_feed_entries ?? false)}
    />
  ) : saved ? (
    <Saved file={saved} busy={save.isPending} onWithFeed={() => run(true)} />
  ) : null;
  return children({ button, result });
}

function Saved({
  file,
  busy,
  onWithFeed,
}: {
  file: CalendarExport;
  busy: boolean;
  onWithFeed: () => void;
}) {
  const { t, i18n } = useTranslation("deadlines");
  const what = [
    file.deadlines > 0 ? t("export.deadlines", { count: file.deadlines }) : null,
    file.exams > 0 ? t("export.exams", { count: file.exams }) : null,
    file.plan_tasks > 0 ? t("export.tasks", { count: file.plan_tasks }) : null,
  ].filter((part): part is string => part !== null);
  return (
    <div role="status" className="space-y-2 text-sm">
      <p className="font-medium">
        {what.length > 0
          ? t("export.saved", { what: formatList(what, i18n.language) })
          : t("export.savedNothing")}
      </p>
      {file.feed_deadlines_left_out > 0 ? (
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
          <p>{t("export.leftOut", { count: file.feed_deadlines_left_out })}</p>
          <Button type="button" variant="outline" size="sm" disabled={busy} onClick={onWithFeed}>
            {t("export.withFeed")}
          </Button>
        </div>
      ) : null}
      <p className="text-muted-foreground">{t("export.copy")}</p>
    </div>
  );
}
