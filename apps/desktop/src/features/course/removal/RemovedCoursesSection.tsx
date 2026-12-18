import { TriangleAlert } from "lucide-react";
import { type ReactNode, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { toApiError } from "@/api/errors";
import { useStatus } from "@/api/queries";
import {
  useForgetRemovedCourse,
  usePurgeRemovedCourses,
  useRemovedCourses,
  useRestoreCourse,
} from "@/api/removalQueries";
import type { RemovedCourse } from "@/api/types";
import { ErrorState } from "@/components/common/ErrorState";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { Spinner } from "@/components/ui/spinner";
import { isWindows } from "@/lib/appearance";
import { useReturnFocus } from "@/lib/focus";
import { formatDate } from "@/lib/format";
import { useApiErrorText } from "@/lib/useApiErrorText";
import { Notice } from "../../courses/parts/Notice";
import { SettingsSection } from "../../settings/SettingsSection";
import { useFilesKeptNote, useRestoreFailureText } from "./restoreText";
import { useRestoreWarnings } from "./restoreWarnings";

/**
 * Settings → "Removed courses" (calendar design §8.5): each removed course with Undo and
 * "Delete now" while its data waits the 7 days, then Restore (syncs it again) and Forget. When
 * moving its files to the Trash failed: "Try again", and "Delete files permanently" with its
 * own confirmation, the only way files are deleted for good. Above the list, a note while the
 * pre-update backup waits to be deleted with a removed course.
 */
export function RemovedCoursesSection() {
  const { t } = useTranslation("removal");
  const removed = useRemovedCourses();
  const status = useStatus();
  // An action can take its own button away: the row is gone, or has other buttons now. Then focus
  // continues from the list. A student who went on to something else meanwhile keeps their focus,
  // and one who only scrolled away keeps their place.
  const listRef = useRef<HTMLDivElement>(null);
  const keepFocus = () =>
    requestAnimationFrame(() => {
      const at = document.activeElement;
      if (!at || at === document.body) listRef.current?.focus({ preventScroll: true });
    });
  const codes = removed.data?.map((course) => course.code) ?? [];

  return (
    <SettingsSection title={t("removed.title")} description={t("removed.description")}>
      {status.data?.backup_deletion_failed ? (
        <Notice
          icon={<TriangleAlert className="size-4 text-warning" aria-hidden />}
          title={t("removed.backupFailedTitle")}
        >
          <p>{t("removed.backupFailedBody")}</p>
        </Notice>
      ) : null}
      <div ref={listRef} tabIndex={-1} className="outline-none">
        {removed.isPending ? (
          <Skeleton className="h-16" />
        ) : removed.isError ? (
          <ErrorState error={removed.error} onRetry={() => void removed.refetch()} />
        ) : removed.data.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t("removed.empty")}</p>
        ) : (
          <ul aria-label={t("removed.listLabel")} className="divide-y border-y">
            {removed.data.map((course) => (
              <RemovedRow
                key={course.removed_id}
                course={course}
                sameCode={codes.filter((code) => code === course.code).length > 1}
                onDone={keepFocus}
              />
            ))}
          </ul>
        )}
      </div>
    </SettingsSection>
  );
}

function RemovedRow({
  course,
  sameCode,
  onDone,
}: {
  course: RemovedCourse;
  /** Another row has this course's code (the same course in another term). */
  sameCode: boolean;
  /** An action ended: looks after the focus. */
  onDone: () => void;
}) {
  const { t, i18n } = useTranslation("removal");
  const errorText = useApiErrorText();
  const restoreFailure = useRestoreFailureText();
  const filesKeptNote = useFilesKeptNote();
  const sayWarnings = useRestoreWarnings();
  const restore = useRestoreCourse();
  const purge = usePurgeRemovedCourses();
  const forget = useForgetRemovedCourse();
  const name = course.code ?? course.name;
  const toTrash = course.source_kind === "canvas" && !course.keep_files;
  const busy = restore.isPending || purge.isPending || forget.isPending;
  // Several rows have the same buttons: each one's accessible name says which course.
  const spoken = sameCode && course.code ? `${course.code} ${course.name}` : name;
  const labelFor = (action: string) => t("removed.actionLabel", { action, course: spoken });

  async function restoreIt() {
    if (busy) return;
    try {
      const outcome = await restore.mutateAsync({ removedId: course.removed_id });
      const note = filesKeptNote(outcome.files_kept);
      if (outcome.restored) toast.success(t("removed.restored", { course: name }), note);
      else toast.error(restoreFailure(course, outcome), note);
      sayWarnings(course, outcome);
    } catch (error) {
      toast.error(errorText(error));
    }
    onDone();
  }

  /**
   * Stage 2 for this course. `permanent` is true only from "Delete files permanently", after
   * the Trash failed; "Delete now" and "Try again" never delete files for good.
   */
  async function purgeIt(permanent: boolean, done: string, stillPending: string) {
    const id = course.removed_id;
    try {
      const report = await purge.mutateAsync({
        removedIds: [id],
        permanentIfNoTrash: permanent,
      });
      const dataWaits = course.state === "pending";
      const failed = report.failed.includes(id);
      const filesWait = report.files_pending.includes(id);
      if (report.not_set_aside.includes(id))
        toast.warning(t("removed.notDeletedYet", { course: name }));
      else if (failed && dataWaits) toast.warning(t("removed.notDeletedError", { course: name }));
      else if (failed || filesWait) toast.warning(stillPending);
      // The Trash is tried first here too: it may have taken the files this time.
      else if (permanent && !report.deleted_permanently.includes(id))
        toast.success(t("removed.movedToTrash", { course: name }));
      else toast.success(done);
      if (report.backup_failed) toast.warning(t("toast.backupFailed"));
    } catch (error) {
      toast.error(errorText(error));
    }
    onDone();
  }

  async function forgetIt() {
    try {
      await forget.mutateAsync({ removedId: course.removed_id });
      toast.success(t("removed.forgotten", { course: name }));
    } catch (error) {
      // Files in its folder are set aside first; "invalid" here is when that didn't work.
      toast.error(
        toApiError(error).kind === "invalid"
          ? t("removed.forgetFailed", { course: name })
          : errorText(error),
      );
    }
    onDone();
  }

  // A restore this row didn't start: it runs elsewhere (the CLI, or started before the student
  // left this screen), or it was interrupted; then the next sync settles it, or the student
  // restores it again.
  const stuck = course.state === "restoring" && !restore.isPending;
  const status = restore.isPending
    ? t("removed.restoring")
    : stuck
      ? t("removed.restoreStuck")
      : course.state === "pending"
        ? t(pendingKey(course), {
            date: formatDate(course.removed_at, i18n.language),
            count: course.purge_in_days ?? 0,
          })
        : t("removed.purged", {
            date: formatDate(course.purged_at ?? course.removed_at, i18n.language),
          });

  return (
    <li className="flex flex-wrap items-start justify-between gap-3 py-3 text-sm">
      <div className="min-w-0 space-y-0.5">
        <p className="font-medium">
          {name}
          {course.code ? (
            <span className="font-normal text-muted-foreground"> {course.name}</span>
          ) : null}
        </p>
        <p className="flex items-center gap-1.5 text-muted-foreground" aria-live="polite">
          {restore.isPending ? <Spinner aria-hidden /> : null}
          {status}
        </p>
        {course.keep_files && course.source_kind === "canvas" ? (
          <p className="text-muted-foreground">
            {t(course.state === "pending" ? "removed.keepsFiles" : "removed.keptFiles")}
          </p>
        ) : null}
        {course.files_pending ? (
          <p className="flex items-center gap-1">
            <TriangleAlert className="size-3.5 shrink-0 text-warning" aria-hidden />
            {t("removed.filesPending")}
          </p>
        ) : null}
      </div>
      <div className="flex flex-wrap gap-2">
        {course.state === "pending" ? (
          <>
            <ActionButton
              onClick={() => void restoreIt()}
              busy={busy}
              label={labelFor(t("removed.undo"))}
            >
              {t("removed.undo")}
            </ActionButton>
            <ConfirmButton
              label={t("removed.deleteNow")}
              accessibleLabel={labelFor(t("removed.deleteNow"))}
              onGone={onDone}
              title={t("removed.confirmDeleteNowTitle", { course: name })}
              body={t(
                toTrash ? "removed.confirmDeleteNowBodyCanvas" : "removed.confirmDeleteNowBody",
              )}
              note={isWindows() && toTrash ? t("dialog.windowsTrash") : undefined}
              busy={busy}
              onConfirm={() =>
                purgeIt(
                  false,
                  t("removed.deleted", { course: name }),
                  t("removed.deletedFilesPending", { course: name }),
                )
              }
            />
          </>
        ) : course.state === "purged" ? (
          <>
            {/* Only when the Trash failed, and only with its own confirmation (design §8.3). */}
            {course.files_pending ? (
              <>
                <ActionButton
                  onClick={() =>
                    void purgeIt(
                      false,
                      t("removed.movedToTrash", { course: name }),
                      t("removed.stillPending", { course: name }),
                    )
                  }
                  busy={busy}
                  label={t("removed.tryAgainLabel", { course: spoken })}
                >
                  {t("removed.tryAgain")}
                </ActionButton>
                <ConfirmButton
                  label={t("removed.deletePermanently")}
                  accessibleLabel={labelFor(t("removed.deletePermanently"))}
                  onGone={onDone}
                  title={t("removed.confirmPermanentTitle", { course: name })}
                  body={t("removed.confirmPermanentBody")}
                  busy={busy}
                  onConfirm={() =>
                    purgeIt(
                      true,
                      t("removed.deletedPermanently", { course: name }),
                      t("removed.permanentFailed", { course: name }),
                    )
                  }
                />
              </>
            ) : null}
            <ActionButton
              onClick={() => void restoreIt()}
              busy={busy}
              label={labelFor(t("removed.restore"))}
            >
              {t("removed.restore")}
            </ActionButton>
            {/* Forgetting waits until the files are in the Trash or deleted (Invalid before). */}
            {course.files_pending ? null : (
              <ConfirmButton
                label={t("removed.forget")}
                accessibleLabel={labelFor(t("removed.forget"))}
                onGone={onDone}
                title={t("removed.confirmForgetTitle", { course: name })}
                body={t(
                  course.source_kind === "canvas"
                    ? "removed.confirmForgetBodyCanvas"
                    : "removed.confirmForgetBody",
                )}
                busy={busy}
                onConfirm={forgetIt}
              />
            )}
          </>
        ) : (
          <ActionButton
            onClick={() => void restoreIt()}
            busy={busy}
            label={labelFor(t("removed.restoreAgain"))}
          >
            {t("removed.restoreAgain")}
          </ActionButton>
        )}
      </div>
    </li>
  );
}

/** When a pending course's data goes. Past its 7 days, files to keep can still hold it up. */
function pendingKey(course: RemovedCourse) {
  if (course.purge_in_days) return "removed.pending";
  return course.keep_files && course.source_kind === "canvas"
    ? "removed.pendingDueKeepFiles"
    : "removed.pendingDue";
}

function ActionButton({
  onClick,
  busy,
  label,
  children,
}: {
  onClick: () => void;
  busy: boolean;
  /** An accessible name that starts with the visible text and says which course. */
  label: string;
  children: ReactNode;
}) {
  return (
    <Button
      size="sm"
      variant="outline"
      aria-label={label}
      aria-disabled={busy || undefined}
      className="aria-disabled:opacity-50"
      onClick={() => {
        if (!busy) onClick();
      }}
    >
      {children}
    </Button>
  );
}

/** A button whose action asks first (Delete now, Forget, Delete permanently). */
function ConfirmButton({
  label,
  accessibleLabel,
  title,
  body,
  note,
  busy,
  onConfirm,
  onGone,
}: {
  label: string;
  /** The row button's accessible name; in the dialog the title names the course. */
  accessibleLabel: string;
  title: string;
  body: string;
  /** A second paragraph. */
  note?: string;
  busy: boolean;
  onConfirm: () => Promise<void>;
  /** Where focus goes when the action took this button away before its dialog closed. */
  onGone: () => void;
}) {
  const { t } = useTranslation();
  const returnFocus = useReturnFocus(onGone);
  const [open, setOpen] = useState(false);
  // The closing dialog still takes clicks: only the first one counts.
  const confirmed = useRef(false);
  return (
    <>
      <ActionButton
        onClick={() => {
          confirmed.current = false;
          setOpen(true);
        }}
        busy={busy}
        label={accessibleLabel}
      >
        {label}
      </ActionButton>
      <AlertDialog open={open} onOpenChange={setOpen}>
        <AlertDialogContent {...returnFocus}>
          <AlertDialogHeader>
            <AlertDialogTitle>{title}</AlertDialogTitle>
            <AlertDialogDescription asChild>
              <div className="space-y-2">
                <p>{body}</p>
                {note ? <p>{note}</p> : null}
              </div>
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("actions.cancel")}</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              onClick={() => {
                if (confirmed.current) return;
                confirmed.current = true;
                setOpen(false);
                void onConfirm();
              }}
            >
              {label}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  );
}
