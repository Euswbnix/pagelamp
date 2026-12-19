import { type MouseEvent, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { type ApiError, toApiError } from "@/api/errors";
import { useRemoveSource, useSourceRemovalPreview } from "@/api/queries";
import type { SourceFolder, SourceRecord, SourceRemoval } from "@/api/types";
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
import { Spinner } from "@/components/ui/spinner";
import { isWindows } from "@/lib/appearance";
import { focusPageHeading, useReturnFocus } from "@/lib/focus";
import { formatList } from "@/lib/format";
import { useSyncActivity, useSyncStore } from "@/stores/sync";
import { formatBytes } from "../course/removal/format";

/** What every keychain entry is filed under (`KEYCHAIN_SERVICE` in the core); a source's has its
 * id as the account. */
const KEYCHAIN_SERVICE = "dev.pagelamp";

/**
 * "Remove" for a source: a confirmation that spells out what goes away (courses, settings,
 * secret) and that its download folders go to the Trash, with the student's own files in them;
 * then where each of those folders is. The page holds it, not the source's card, which is gone
 * with the source.
 */
export function RemoveSourceDialog({
  source,
  onClose,
}: {
  /** The source to ask about; null keeps the dialog closed. */
  source: SourceRecord | null;
  onClose: () => void;
}) {
  // After a removal the card (and the button that opened this) goes, so focus moves to the page
  // heading.
  const gone = useRef(false);
  const returnFocus = useReturnFocus(focusPageHeading, gone);
  // A removal can't be cancelled: until it ends, closing the dialog would only hide its result.
  const busy = useRef(false);
  return (
    <AlertDialog
      open={source !== null}
      onOpenChange={(open) => {
        if (!open && !busy.current) onClose();
      }}
    >
      <AlertDialogContent
        {...returnFocus}
        className="max-h-[85vh] overflow-y-auto data-[size=default]:sm:max-w-md"
      >
        {source ? (
          <RemoveSource
            key={source.id}
            source={source}
            onClose={onClose}
            onBusy={(now) => {
              busy.current = now;
            }}
            onRemoved={() => {
              gone.current = true;
            }}
          />
        ) : null}
      </AlertDialogContent>
    </AlertDialog>
  );
}

function RemoveSource({
  source,
  onClose,
  onBusy,
  onRemoved,
}: {
  source: SourceRecord;
  onClose: () => void;
  onBusy: (busy: boolean) => void;
  onRemoved: () => void;
}) {
  const { t } = useTranslation("sources");
  const { t: tr } = useTranslation("removal");
  const { t: tc } = useTranslation();
  const remove = useRemoveSource();
  const [error, setError] = useState<ApiError | null>(null);
  const [result, setResult] = useState<SourceRemoval | null>(null);
  // "A sync is running" is over with that sync.
  const { busy: syncing } = useSyncActivity();
  const [wasSyncing, setWasSyncing] = useState(syncing);
  if (syncing !== wasSyncing) {
    setWasSyncing(syncing);
    if (!syncing && error?.kind === "busy") setError(null);
  }
  // From the click until the answer, also before the button shows it.
  const removing = useRef(false);

  async function confirm(event: MouseEvent) {
    // Keep the dialog open while removing.
    event.preventDefault();
    if (removing.current) return;
    removing.current = true;
    setError(null);
    onBusy(true);
    try {
      const removal = await remove.mutateAsync(source.id);
      // The last sync's lines may name courses that went with the source.
      useSyncStore.getState().forgetCourseLines(source.id);
      onRemoved();
      if (removal.folders.length > 0 || removal.secret_left || removal.backup_left) {
        setResult(removal);
      } else {
        onClose();
        toast.success(t("remove.done", { label: source.label }));
      }
    } catch (err) {
      setError(toApiError(err));
    } finally {
      removing.current = false;
      onBusy(false);
    }
  }

  if (result) {
    return (
      <>
        <AlertDialogHeader>
          <AlertDialogTitle>{t("remove.resultTitle", { label: source.label })}</AlertDialogTitle>
          <AlertDialogDescription asChild>
            <div className="space-y-2">
              {/* The source is gone all the same; these the student may want to finish. */}
              {result.secret_left && source.kind !== "folder" ? (
                <p className="[overflow-wrap:anywhere]">
                  {t(`remove.secretLeft.${source.kind}`, {
                    service: KEYCHAIN_SERVICE,
                    account: source.id,
                  })}
                </p>
              ) : null}
              {result.backup_left ? <p>{tr("toast.backupFailed")}</p> : null}
              {result.folders.length > 0 ? <p>{t("remove.foldersNow")}</p> : null}
            </div>
          </AlertDialogDescription>
        </AlertDialogHeader>
        <FolderList folders={result.folders} />
        <AlertDialogFooter>
          <AlertDialogCancel>{tc("actions.close")}</AlertDialogCancel>
        </AlertDialogFooter>
      </>
    );
  }

  return (
    <>
      <AlertDialogHeader>
        <AlertDialogTitle>{t("remove.title", { label: source.label })}</AlertDialogTitle>
        <AlertDialogDescription asChild>
          <div className="space-y-2">
            <p>{t(`remove.description.${source.kind}`)}</p>
            {source.kind === "canvas" ? (
              // A sync can still download files: they are counted again when it ends.
              <DownloadFolders
                sourceId={source.id}
                asking={(remove.isIdle || remove.isError) && !syncing}
              />
            ) : null}
          </div>
        </AlertDialogDescription>
      </AlertDialogHeader>
      {error ? (
        <div role="alert" className="space-y-2 text-sm">
          <p className="text-destructive">
            {tc(`errors.${error.kind}`)} {error.message}
          </p>
          {/* What was moved before it failed. */}
          {error.folders.length > 0 ? <p>{t("remove.foldersNow")}</p> : null}
          <FolderList folders={error.folders} />
        </div>
      ) : null}
      <AlertDialogFooter>
        <AlertDialogCancel
          aria-disabled={remove.isPending || undefined}
          className="aria-disabled:opacity-50"
        >
          {tc("actions.cancel")}
        </AlertDialogCancel>
        <AlertDialogAction
          variant="destructive"
          onClick={confirm}
          aria-disabled={remove.isPending || undefined}
          aria-busy={remove.isPending}
          className="aria-disabled:opacity-50"
        >
          {remove.isPending ? <Spinner aria-hidden /> : null}
          {remove.isPending ? t("remove.removing") : t("remove.confirm")}
        </AlertDialogAction>
      </AlertDialogFooter>
    </>
  );
}

/** Where each folder is now. */
function FolderList({ folders }: { folders: SourceFolder[] }) {
  const { t } = useTranslation("sources");
  if (folders.length === 0) return null;
  return (
    <ul className="divide-y border-y text-sm">
      {folders.map((folder) => (
        <li key={folder.path ?? folder.name} className="py-2 [overflow-wrap:anywhere]">
          <span className="font-medium">{folder.name}</span>{" "}
          <span className="text-muted-foreground">
            {t(`remove.outcome.${folder.outcome}`, { path: folder.path })}
          </span>
        </li>
      ))}
    </ul>
  );
}

/**
 * What happens to the download folders, with the files on disk counted once that is known. The
 * question doesn't wait for it: without the count it says the same.
 */
function DownloadFolders({ sourceId, asking }: { sourceId: string; asking: boolean }) {
  const { t, i18n } = useTranslation("sources");
  const { t: tr } = useTranslation("removal");
  const preview = useSourceRemovalPreview(sourceId, asking).data;
  const uncounted = preview?.uncounted_folders ?? [];
  // Nothing goes to the Trash only when that is known.
  const toTrash = !preview || preview.downloaded_files > 0 || uncounted.length > 0;
  const list = (names: string[]) => ({
    count: names.length,
    folders: formatList(names, i18n.language),
  });
  return (
    <>
      {preview && preview.downloaded_files > 0 ? (
        <p>
          {t(uncounted.length > 0 ? "remove.foldersAtLeast" : "remove.foldersCounted", {
            count: preview.downloaded_files,
            size: formatBytes(preview.downloaded_bytes, i18n.language),
          })}
        </p>
      ) : toTrash ? (
        <p>{t("remove.folders")}</p>
      ) : null}
      {uncounted.length > 0 ? <p>{t("remove.uncounted", list(uncounted))}</p> : null}
      {toTrash && isWindows() ? <p>{tr("dialog.windowsTrash")}</p> : null}
      {preview && preview.shared_folders.length > 0 ? (
        <p>{t("remove.shared", list(preview.shared_folders))}</p>
      ) : null}
      {preview && preview.linked_folders.length > 0 ? (
        <p>{t("remove.linked", list(preview.linked_folders))}</p>
      ) : null}
      <p>{t("remove.kept")}</p>
    </>
  );
}
