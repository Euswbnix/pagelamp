import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { useApi } from "@/api/context";
import { useApiErrorText } from "@/lib/useApiErrorText";
import { translateWithText } from "../timeline/evidence";

/**
 * Open a material that is a file on this computer, or show it in its folder: the shell does it,
 * the page never sees the path. Says so when there is no file to open.
 */
export function useLocalFile(materialId: string, title: string) {
  const { t } = useTranslation("proposals");
  const api = useApi();
  const errorText = useApiErrorText();
  return async (action: "open" | "reveal") => {
    try {
      const done =
        action === "open"
          ? await api.openMaterial(materialId)
          : await api.revealMaterial(materialId);
      // The material's title is plain text from the source: never interpolated.
      if (!done) toast(translateWithText(t, "card.fileUnavailable", {}, { title }));
    } catch (error) {
      toast.error(errorText(error));
    }
  };
}
