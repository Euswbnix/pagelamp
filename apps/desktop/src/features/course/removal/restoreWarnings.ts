import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { useSources } from "@/api/queries";
import type { RemovedCourse, RestoreOutcome } from "@/api/types";
import { useSyncStore } from "@/stores/sync";

/**
 * What the sync of a restore said (no later one says it again): how much, in a toast, and the
 * text itself on Sources & sync.
 */
export function useRestoreWarnings() {
  const { t } = useTranslation("removal");
  const sources = useSources();
  return ({ source_id }: RemovedCourse, { warnings }: RestoreOutcome) => {
    if (warnings.length === 0) return;
    const label = sources.data?.find((source) => source.id === source_id)?.label ?? source_id;
    useSyncStore.getState().keepWarnings({ sourceId: source_id, label, warnings });
    toast.warning(t("removed.syncWarnings", { count: new Set(warnings).size }));
  };
}
