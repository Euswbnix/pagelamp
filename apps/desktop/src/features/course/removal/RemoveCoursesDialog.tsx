import { useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { toApiError } from "@/api/errors";
import { useStatus } from "@/api/queries";
import {
  useInvalidateAll,
  useRemovalPreview,
  useRemoveCourses,
  useSnoozeRemovalSuggestions,
  useUndoRemoval,
} from "@/api/removalQueries";
import type {
  CourseLifecycleEntry,
  LostAfterPurge,
  RemovalPreview,
  RemovalReport,
  RemovedCourse,
} from "@/api/types";
import { ErrorState } from "@/components/common/ErrorState";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Label } from "@/components/ui/label";
import { Spinner } from "@/components/ui/spinner";
import { isWindows } from "@/lib/appearance";
import { focusPageHeading, useReturnFocus } from "@/lib/focus";
import { formatList } from "@/lib/format";
import { folderNotFound } from "@/lib/phase";
import { useApiErrorText } from "@/lib/useApiErrorText";
import { cn } from "@/lib/utils";
import { useSyncStore } from "@/stores/sync";
import { evidenceText } from "../timeline/evidence";
import { formatBytes } from "./format";
import { useFilesKeptNote, useRestoreFailureText } from "./restoreText";

/** What a later sync can't bring back (a course that can't be synced again has its own line). */
const LOST_ORDER: LostAfterPurge[] = ["old_announcements", "locked_files"];

/** Also when the files couldn't be counted: there can be some. */
const hasDownloads = (preview: RemovalPreview) =>
  preview.items.some((item) => item.downloaded_files > 0 || item.uncounted_folders.length > 0);

/**
 * Remove courses from PageLamp (calendar design §8.7). "review" is the checklist opened from the
 * banner or the Past group: suggested courses ticked, each with its evidence and a "Keep". "one"
 * is a single course (course → Settings). Both spell out what is deleted, what stays, the undo
 * window and what a later sync can't bring back, and offer the three options. Remove waits for
 * the preview of the ticked courses, and the dialog stays open until its answer is there. Stage 1
 * happens at once; the toast offers Undo (not after "Delete now").
 */
export function RemoveCoursesDialog({
  open,
  onOpenChange,
  mode,
  candidates,
  initiallySelected,
  onRemoved,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  mode: "review" | "one";
  candidates: CourseLifecycleEntry[];
  initiallySelected: string[];
  /** After a successful removal (e.g. leave the removed course's page). */
  onRemoved?: (report: RemovalReport) => void;
}) {
  const { t } = useTranslation("removal");
  const { t: tc } = useTranslation();
  // Every opener goes with the courses (a past one's section, the banner) or may.
  const gone = useRef(false);
  const returnFocus = useReturnFocus(focusPageHeading, gone);
  const errorText = useApiErrorText();
  const restoreFailure = useRestoreFailureText();
  const filesKeptNote = useFilesKeptNote();
  const remove = useRemoveCourses();
  const snooze = useSnoozeRemovalSuggestions();
  const undo = useUndoRemoval();
  const refresh = useInvalidateAll();
  const ids = { options: useId(), list: useId() };

  const [kept, setKept] = useState<string[]>([]);
  const [selected, setSelected] = useState<string[]>(initiallySelected);
  const [keepFiles, setKeepFiles] = useState(false);
  const [purgeNow, setPurgeNow] = useState(false);
  const [deleteBackup, setDeleteBackup] = useState<boolean | null>(null);
  const [busy, setBusy] = useState(false);
  // The courses whose "Keep" is being saved.
  const [keeping, setKeeping] = useState<string[]>([]);

  // "A sync is running" is over with that sync.
  const syncing = useStatus().data?.sync_in_progress === true;
  const [wasSyncing, setWasSyncing] = useState(syncing);
  if (syncing !== wasSyncing) {
    setWasSyncing(syncing);
    if (!syncing) setBusy(false);
  }

  // From the click until the answer, also before the button shows it.
  const removing = useRef(false);
  // Meanwhile the dialog shows what it was asked to remove: a refresh of the lists already
  // leaves those courses out.
  const [asked, setAsked] = useState<CourseLifecycleEntry[] | null>(null);

  // Each opening starts from the suggestions again. While it's open the choices are the
  // student's: "Keep" and a sync change the suggestions, not what is ticked.
  const [wasOpen, setWasOpen] = useState(false);
  if (open !== wasOpen) {
    setWasOpen(open);
    if (open) {
      setSelected(initiallySelected);
      setKept([]);
      setKeepFiles(false);
      setPurgeNow(false);
      setDeleteBackup(null);
      setBusy(false);
    }
  }

  const rows = asked ?? candidates.filter((c) => !kept.includes(c.course_id));
  const chosen = rows.map((r) => r.course_id).filter((id) => selected.includes(id));
  // Not while removing: the refresh after it would ask about courses that are gone.
  const preview = useRemovalPreview(chosen, open && !remove.isPending);
  // The answer about the courses ticked now: not the last selection's (placeholder), a failure, or
  // one from before that is being read again (files may have come since).
  const settled = !preview.isPlaceholderData && !preview.isFetching && !preview.isError;
  const current = settled ? preview.data : undefined;
  const ready = open && chosen.length > 0 && current !== undefined && !remove.isPending;
  const backup = preview.data?.backup ?? null;
  // Nothing to keep without downloaded files (a folder course's are the student's own). Until
  // an answer says so, the box stays.
  const offerKeepFiles = preview.data
    ? hasDownloads(preview.data) || (!current && keepFiles)
    : true;
  // The backup box starts as the facade suggests, until the student changes it.
  const backupChecked = deleteBackup ?? backup?.delete_by_default ?? false;

  // Nothing left to review ("Keep" on the last one, or a sync): the dialog is done.
  const done = open && rows.length === 0 && !remove.isPending;
  useEffect(() => {
    if (done) onOpenChange(false);
  }, [done, onOpenChange]);

  function toggle(id: string, on: boolean) {
    setSelected((list) => (on ? [...list, id] : list.filter((x) => x !== id)));
  }

  async function keep(entry: CourseLifecycleEntry) {
    const name = entry.code ?? entry.name;
    const ticked = selected.includes(entry.course_id);
    // From the click on: Remove must not take it while the answer is on its way.
    toggle(entry.course_id, false);
    setKeeping((list) => [...list, entry.course_id]);
    try {
      await snooze.mutateAsync({ courseIds: [entry.course_id], kind: "keep" });
      setKept((list) => [...list, entry.course_id]);
      toast.success(t("dialog.kept", { course: name }));
    } catch (error) {
      if (ticked) toggle(entry.course_id, true);
      toast.error(errorText(error));
    } finally {
      setKeeping((list) => list.filter((id) => id !== entry.course_id));
    }
  }

  async function confirm() {
    // aria-disabled doesn't stop a click.
    if (removing.current || !ready) return;
    removing.current = true;
    setAsked(rows);
    setBusy(false);
    try {
      const report = await remove.mutateAsync({
        courseIds: chosen,
        options: {
          reason: null,
          keep_downloaded_files: keepFiles && hasDownloads(current),
          purge_now: purgeNow,
          delete_pre_update_backup: !!current.backup && backupChecked,
        },
      });
      // The last sync's lines may name a course that is gone now.
      useSyncStore.getState().forgetCourseLines();
      gone.current = true;
      onOpenChange(false);
      announce(report);
      onRemoved?.(report);
    } catch (error) {
      if (toApiError(error).kind === "busy") setBusy(true);
      else toast.error(errorText(error));
    } finally {
      removing.current = false;
      setAsked(null);
    }
  }

  function announce(report: RemovalReport) {
    // All of them are removed; "Delete now" can still leave the data of some, as the report says.
    const waiting = new Set([...report.not_set_aside, ...report.failed]);
    const done = report.removed.filter((r) => !waiting.has(r.removed_id));
    const count = done.length;
    const course = done[0]?.code ?? done[0]?.name ?? "";
    // The courses are removed either way; a backup that wouldn't go stays in the data folder.
    if (report.backup_failed) toast.warning(t("toast.backupFailed"));
    if (report.not_set_aside.length > 0) toast.warning(t("toast.notDeletedYet"));
    if (report.failed.length > 0) toast.warning(t("toast.notDeletedError"));
    if (count === 0) return;
    if (report.purged_now) {
      // The data is gone either way; files the Trash refused wait in "Removed courses".
      if (done.some((r) => r.files_pending)) toast.warning(t("toast.deletedFilesPending"));
      else toast.success(t("toast.deleted", { count, course }));
      return;
    }
    // The closing toast still takes clicks: only the first one counts.
    let undone = false;
    const onClick = () => {
      if (undone) return;
      undone = true;
      void undoAll(report.removed);
    };
    toast.success(t("toast.removed", { count, course }), {
      action: { label: t("toast.undo"), onClick },
    });
  }

  /** "Removal undone" only when every course is back; else each one that isn't, and why. */
  async function undoAll(removed: RemovedCourse[]) {
    const results = await undo(removed.map((r) => r.removed_id));
    const errors = new Set<string>();
    for (const { removedId, outcome, error } of results) {
      const course = removed.find((r) => r.removed_id === removedId);
      // An automatic sync may have waited for this dialog to close.
      if (!outcome)
        errors.add(toApiError(error).kind === "busy" ? t("toast.undoBusy") : errorText(error));
      else if (course && !outcome.restored)
        toast.error(restoreFailure(course, outcome), filesKeptNote(outcome.files_kept));
    }
    for (const text of errors) toast.error(text);
    if (results.every((r) => r.outcome?.restored))
      toast.success(t("toast.undone"), filesKeptNote(results.some((r) => r.outcome?.files_kept)));
  }

  const single = mode === "one" ? rows[0] : undefined;
  const title =
    mode === "one" && single
      ? t("dialog.titleOne", { course: single.code ?? single.name })
      : t("dialog.titleReview");

  // A removal can't be cancelled: until it ends, closing the dialog would only hide it.
  function close() {
    if (!remove.isPending) onOpenChange(false);
  }

  return (
    <Dialog open={open} onOpenChange={(next) => (next ? onOpenChange(true) : close())}>
      <DialogContent {...returnFocus} className="max-h-[85vh] overflow-y-auto sm:max-w-xl">
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription>{t("dialog.description")}</DialogDescription>
        </DialogHeader>

        {mode === "review" ? (
          <fieldset disabled={remove.isPending} className="space-y-2">
            <legend id={ids.list} className="mb-2 text-sm font-medium">
              {t("dialog.listLabel")}
            </legend>
            <ul className="divide-y border-y">
              {rows.map((entry) => (
                <CandidateRow
                  key={entry.course_id}
                  entry={entry}
                  checked={selected.includes(entry.course_id)}
                  onCheckedChange={(on) => toggle(entry.course_id, on)}
                  onKeep={() => void keep(entry)}
                  keeping={keeping.includes(entry.course_id)}
                />
              ))}
            </ul>
          </fieldset>
        ) : single ? (
          <p className="text-sm text-muted-foreground">
            <EvidenceLine entry={single} />
          </p>
        ) : null}

        {chosen.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t("dialog.noneSelected")}</p>
        ) : preview.isError ? (
          // The lists too: a course may be gone since they were read.
          <ErrorState error={preview.error} onRetry={() => void refresh()} />
        ) : (
          <PreviewDetails
            preview={preview.data}
            updating={!current}
            keepFiles={keepFiles}
            purgeNow={purgeNow}
          />
        )}

        <fieldset id={ids.options} disabled={remove.isPending} className="space-y-3">
          {offerKeepFiles ? (
            <Option
              checked={keepFiles}
              onCheckedChange={setKeepFiles}
              label={t("dialog.keepFiles")}
              hint={t("dialog.keepFilesHint")}
            />
          ) : null}
          <Option
            checked={purgeNow}
            onCheckedChange={setPurgeNow}
            label={t("dialog.purgeNow")}
            hint={t("dialog.purgeNowHint")}
          />
          {backup ? (
            <Option
              checked={backupChecked}
              onCheckedChange={setDeleteBackup}
              label={t("dialog.backup")}
              hint={
                backup.delete_by_default
                  ? t("dialog.backupOld", { days: backup.age_days })
                  : backup.age_days === 0
                    ? t("dialog.backupNew")
                    : t("dialog.backupRecent", { count: backup.age_days })
              }
              note={t("dialog.backupWithData")}
            />
          ) : null}
        </fieldset>

        {busy ? (
          <p role="alert" className="text-sm text-destructive">
            {t("dialog.busy")}
          </p>
        ) : null}

        <DialogFooter>
          <Button
            variant="outline"
            aria-disabled={remove.isPending || undefined}
            className="aria-disabled:opacity-50"
            onClick={close}
          >
            {tc("actions.cancel")}
          </Button>
          <Button
            variant="destructive"
            aria-disabled={!ready || undefined}
            aria-busy={remove.isPending || undefined}
            className="aria-disabled:opacity-50"
            onClick={() => void confirm()}
          >
            {remove.isPending ? <Spinner aria-hidden /> : null}
            {remove.isPending
              ? t("dialog.removing")
              : t("dialog.confirm", { count: chosen.length })}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

function CandidateRow({
  entry,
  checked,
  onCheckedChange,
  onKeep,
  keeping,
}: {
  entry: CourseLifecycleEntry;
  checked: boolean;
  onCheckedChange: (checked: boolean) => void;
  onKeep: () => void;
  keeping: boolean;
}) {
  const { t } = useTranslation("removal");
  const id = useId();
  const name = entry.code ?? entry.name;
  return (
    <li className="flex items-start gap-3 py-2.5">
      <Checkbox
        id={id}
        checked={checked}
        onCheckedChange={(value) => onCheckedChange(value === true)}
        aria-describedby={`${id}-evidence`}
        className="mt-0.5"
      />
      <div className="min-w-0 flex-1">
        <Label htmlFor={id} className="flex flex-wrap items-center gap-2 font-medium">
          {name}
          {entry.code ? (
            <span className="font-normal text-muted-foreground">{entry.name}</span>
          ) : null}
          {entry.hidden ? <Badge variant="outline">{t("dialog.hidden")}</Badge> : null}
        </Label>
        <p id={`${id}-evidence`} className="text-xs text-muted-foreground">
          <EvidenceLine entry={entry} />
        </p>
      </div>
      <Button
        size="xs"
        variant="ghost"
        aria-label={t("dialog.keepLabel", { course: name })}
        aria-disabled={keeping || undefined}
        className="aria-disabled:opacity-50"
        onClick={() => {
          if (!keeping) onKeep();
        }}
      >
        {t("dialog.keep")}
      </Button>
    </li>
  );
}

/** The lifecycle's evidence as one line: "The session ended … · Nothing new since …". */
function EvidenceLine({ entry }: { entry: CourseLifecycleEntry }) {
  const { t, i18n } = useTranslation("calendar");
  const { state, evidence_items: evidence } = entry.lifecycle;
  const missing = folderNotFound(entry.lifecycle);
  const lines = evidence
    .filter((item) => !missing || item.code !== "folder_not_found")
    .map((item) => evidenceText(item, t, i18n.language));
  const label = missing ? t("phase.folderNotFound") : t(`status.state.${state}`);
  return <>{[label, ...lines].join(" · ")}</>;
}

/**
 * What the removal does, with the choices below it as they are ticked. While `updating`, the
 * numbers are the last selection's: they stay for the layout, dimmed and marked busy.
 */
function PreviewDetails({
  preview,
  updating,
  keepFiles,
  purgeNow,
}: {
  preview?: RemovalPreview;
  updating: boolean;
  keepFiles: boolean;
  purgeNow: boolean;
}) {
  const { t, i18n } = useTranslation("removal");
  if (!preview) {
    return (
      <p className="flex items-center gap-2 text-sm text-muted-foreground" role="status">
        <Spinner aria-hidden />
        {t("dialog.loading")}
      </p>
    );
  }
  const sum = (pick: (item: RemovalPreview["items"][number]) => number) =>
    preview.items.reduce((n, item) => n + pick(item), 0);
  const files = sum((i) => i.downloaded_files);
  const deadlines = sum((i) => i.deadlines);
  const generated = sum((i) => i.generated_items);
  const custom = preview.items.filter((i) => i.custom_settings).length;
  const uncounted = [...new Set(preview.items.flatMap((i) => i.uncounted_folders))];
  const size = formatBytes(
    sum((i) => i.downloaded_bytes),
    i18n.language,
  );
  const folderNames = formatList(uncounted, i18n.language);
  const filesLine =
    uncounted.length === 0
      ? files > 0
        ? t("dialog.files", { count: files, size })
        : null
      : files > 0
        ? t("dialog.filesAtLeast", { count: files, size, folders: folderNames })
        : t("dialog.filesNotCounted", { folders: folderNames });
  const deleted = [
    t("dialog.materials", { count: sum((i) => i.materials) }),
    keepFiles ? null : filesLine,
    deadlines > 0 ? t("dialog.deadlines", { count: deadlines }) : null,
    generated > 0 ? t("dialog.generated", { count: generated }) : null,
  ].filter((line): line is string => line !== null);
  const loses = (reason: LostAfterPurge) =>
    preview.items.some((i) => i.lost_after_purge.includes(reason));
  const lost = LOST_ORDER.filter(loses);
  const cannotSync = preview.items.filter((i) => i.cannot_sync_again);
  const folders = preview.items.some((i) => i.own_folder_untouched);
  const shared = [...new Set(preview.items.flatMap((i) => i.shared_folders))];

  return (
    <div
      className={cn("pl-callout space-y-3 px-3 py-2.5 text-sm", updating && "opacity-50")}
      aria-busy={updating || undefined}
    >
      <Section title={t("dialog.deletedTitle")}>
        <ul className="list-disc space-y-0.5 pl-5">
          {deleted.map((line) => (
            <li key={line}>{line}</li>
          ))}
        </ul>
        {isWindows() && filesLine && !keepFiles ? <p>{t("dialog.windowsTrash")}</p> : null}
      </Section>
      <Section title={t("dialog.keptTitle")}>
        <ul className="list-disc space-y-0.5 pl-5">
          {folders ? <li>{t("dialog.keptFolders")}</li> : null}
          {keepFiles && filesLine ? <li>{filesLine}</li> : null}
          {shared.length > 0 ? (
            <li>
              {t("dialog.sharedFolders", {
                count: shared.length,
                folders: formatList(shared, i18n.language),
              })}
            </li>
          ) : null}
          {custom > 0 ? <li>{t("dialog.customSettings", { count: custom })}</li> : null}
          <li>{t("dialog.keptNames")}</li>
        </ul>
      </Section>
      <Section title={t("dialog.undoTitle")}>
        <p>{t(purgeNow ? "dialog.purgeNowHint" : "dialog.undoBody")}</p>
        {cannotSync.map((item) => (
          <p key={item.course_id}>{t("dialog.cannotSync", { course: item.code ?? item.name })}</p>
        ))}
        {lost.length > 0 ? (
          <>
            <p>{t("dialog.notBackTitle")}</p>
            <ul className="list-disc space-y-0.5 pl-5">
              {lost.map((reason) => (
                <li key={reason}>{t(`lost.${reason}`)}</li>
              ))}
            </ul>
          </>
        ) : null}
        {loses("redownload_counts_as_viewing") ? (
          <p>{t("lost.redownload_counts_as_viewing")}</p>
        ) : null}
      </Section>
    </div>
  );
}

function Section({ title, children }: { title: string; children: React.ReactNode }) {
  const id = useId();
  return (
    <section aria-labelledby={id} className="space-y-1">
      <h3 id={id} className="font-medium">
        {title}
      </h3>
      <div className="space-y-1 text-muted-foreground">{children}</div>
    </section>
  );
}

function Option({
  checked,
  onCheckedChange,
  label,
  hint,
  note,
}: {
  checked: boolean;
  onCheckedChange: (checked: boolean) => void;
  label: string;
  hint: string;
  /** A second line under the hint, read with it. */
  note?: string;
}) {
  const id = useId();
  return (
    <div className="flex items-start gap-3">
      <Checkbox
        id={id}
        checked={checked}
        onCheckedChange={(value) => onCheckedChange(value === true)}
        aria-describedby={note ? `${id}-hint ${id}-note` : `${id}-hint`}
        className="mt-0.5"
      />
      <div className="space-y-0.5">
        <Label htmlFor={id}>{label}</Label>
        <p id={`${id}-hint`} className="text-xs text-muted-foreground">
          {hint}
        </p>
        {note ? (
          <p id={`${id}-note`} className="text-xs text-muted-foreground">
            {note}
          </p>
        ) : null}
      </div>
    </div>
  );
}
