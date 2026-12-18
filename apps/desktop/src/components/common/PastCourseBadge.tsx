import { Archive } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { CourseLifecycle } from "@/api/types";
import { Badge } from "@/components/ui/badge";
import { folderNotFound } from "@/lib/phase";

/**
 * "Past course": the lifecycle puts the course under Past (it looks finished, or has been
 * inactive for a long time, or its folder is missing; calendar design §8.1). Its data is kept and its deadlines still
 * remind; only the grouping changes. Renders nothing for other courses.
 */
export function PastCourseBadge({ lifecycle }: { lifecycle: CourseLifecycle }) {
  const { t } = useTranslation();
  const { t: tcal } = useTranslation("calendar");
  if (lifecycle.group !== "past") return null;
  const why = folderNotFound(lifecycle)
    ? "folder_not_found"
    : lifecycle.state === "inactive"
      ? "inactive"
      : "ended";
  return (
    <Badge variant="outline" title={tcal(`pastBadge.${why}`)}>
      <Archive aria-hidden />
      {t("pastCourse.badge")}
    </Badge>
  );
}
