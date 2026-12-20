import type { ReactNode } from "react";
import { ArrowUpRightIcon, type LucideIcon } from "lucide-react";

import { cn } from "~/lib/utils";
import { SharedTooltipTrigger } from "~/components/ui/shared-tooltip";
import { WorkLogButton, WorkLogRow } from "./WorkLog";

export function TimelineSystemDivider(props: {
  readonly label: string;
  readonly detail?: ReactNode | null;
  readonly centerDetail?: boolean;
  readonly tone?: "neutral" | "danger";
  readonly icon?: LucideIcon;
  readonly actionLabel?: string;
  readonly onAction?: () => void;
  readonly secondaryAction?: {
    readonly label: string;
    readonly tooltip?: string | undefined;
    readonly disabled?: boolean | undefined;
    readonly onAction: () => void;
  };
}) {
  const Icon = props.icon;
  const danger = props.tone === "danger";
  // The slot stays without an icon so the text lines up with the work rows.
  const icon = (
    <span
      className={cn(
        "flex size-4 items-center justify-center",
        danger ? "text-destructive" : "text-icon-muted",
      )}
    >
      {Icon ? <Icon aria-hidden className="block size-4 shrink-0 stroke-2" /> : null}
    </span>
  );
  const inlineDetail = props.detail != null && typeof props.detail !== "string";
  const label = (
    <span
      className={cn(
        "flex min-w-0 flex-wrap gap-1.5",
        props.centerDetail ? "items-center" : "items-baseline",
        danger && "text-destructive",
        props.onAction && !danger && "group-hover/timeline-row:text-foreground",
      )}
    >
      <span className="max-w-full shrink-0">{props.label}</span>
      {props.detail ? (
        <span
          className={cn(
            "min-w-0 opacity-70",
            inlineDetail ? "inline-flex items-center" : "truncate",
          )}
        >
          {props.detail}
        </span>
      ) : null}
    </span>
  );

  return (
    <div
      className={cn(
        "py-1",
        props.secondaryAction && "flex min-w-0 items-center justify-between gap-2",
      )}
    >
      {props.onAction ? (
        <SharedTooltipTrigger
          render={
            <WorkLogButton
              aria-label={props.actionLabel}
              onClick={props.onAction}
              icon={icon}
              label={label}
              wrapLabel
            />
          }
          label={props.actionLabel}
        />
      ) : (
        <WorkLogRow icon={icon} label={label} wrapLabel />
      )}
      {props.secondaryAction ? (
        <SharedTooltipTrigger
          render={
            <button
              type="button"
              disabled={props.secondaryAction.disabled}
              onClick={props.secondaryAction.onAction}
              className="flex shrink-0 cursor-pointer items-center gap-1 rounded-full border border-border/70 bg-background px-2.5 py-1 text-2xs font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70 disabled:cursor-not-allowed disabled:opacity-50"
            />
          }
          label={props.secondaryAction.tooltip ?? props.secondaryAction.label}
        >
          <ArrowUpRightIcon className="size-3 shrink-0" />
          {props.secondaryAction.label}
        </SharedTooltipTrigger>
      ) : null}
    </div>
  );
}
