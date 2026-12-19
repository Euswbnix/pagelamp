import { useTranslation } from "react-i18next";
import type { RemovedCourse, RestoreOutcome } from "@/api/types";

/** Why an undo or a restore didn't bring the course back, for a toast. */
export function useRestoreFailureText() {
  const { t } = useTranslation("removal");
  return (course: RemovedCourse, outcome: RestoreOutcome) => {
    const reason =
      outcome.failure === "not_listed" && course.source_kind === "folder"
        ? "not_listed_folder"
        : (outcome.failure ?? "other");
    return t(`removed.restoreFailed.${reason}`, { course: course.code ?? course.name });
  };
}

/** A second line for an undo's or a restore's toast: files still in the course's folder were kept. */
export function useFilesKeptNote() {
  const { t } = useTranslation("removal");
  return (filesKept: boolean) => (filesKept ? { description: t("removed.filesKept") } : undefined);
}
