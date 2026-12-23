import { ShieldCheck } from "lucide-react";
import { useTranslation } from "react-i18next";
import { AI_WRITING_ENABLED } from "@/lib/features";
import { cn } from "@/lib/utils";

/**
 * Without the writing screens nobody can turn on the weekly note for Mondays, so the words about
 * it are left out: AI reads only when the student asks.
 */
const TEXT = AI_WRITING_ENABLED
  ? ({ full: "disclosure.full", short: "disclosure.short" } as const)
  : ({ full: "disclosure.fullOnAsk", short: "disclosure.shortOnAsk" } as const);

/**
 * The required AI disclosure (docs/ARCHITECTURE.md §3.6). `full` is the exact policy wording;
 * `short` is a one-line summary for tight spaces — use `full` at least once per flow.
 */
export function AiDisclosure({
  variant = "full",
  className,
}: {
  variant?: "full" | "short";
  className?: string;
}) {
  const { t } = useTranslation();
  return (
    <div
      className={cn(
        "pl-callout pl-prose flex gap-3 p-4 text-sm leading-relaxed text-muted-foreground",
        className,
      )}
    >
      <ShieldCheck className="mt-0.5 size-4 shrink-0 text-foreground" aria-hidden />
      <p>{t(TEXT[variant])}</p>
    </div>
  );
}
