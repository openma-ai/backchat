import type { ScopedThreadRef } from "@t3tools/contracts";
import { type HtmlRenderReference } from "@t3tools/shared/htmlRender";
import { T, useGT } from "gt-react";
import { GripHorizontalIcon, Maximize2Icon, Minimize2Icon, XIcon } from "lucide-react";
import { useRef, useState } from "react";
import { createPortal } from "react-dom";

import { HtmlRenderDocument } from "../files/BrowserDocumentFrame";
import { Button } from "../ui/button";

const DEFAULT_WIDTH = 440;
const DEFAULT_HEIGHT = 340;
const MIN_WIDTH = 300;
const MIN_HEIGHT = 200;

interface HtmlRenderPipWindowProps {
  readonly src: string;
  readonly htmlRender: HtmlRenderReference;
  readonly threadRef?: ScopedThreadRef | undefined;
  readonly onExpandFullscreen: () => void;
  readonly onClose: () => void;
}

/** Unified floating Picture-in-Picture container shared by html_render and MCP Apps frames. */
export function HtmlRenderPipWindow({
  src,
  htmlRender,
  threadRef,
  onExpandFullscreen,
  onClose,
}: HtmlRenderPipWindowProps) {
  const gt = useGT();
  const [minimized, setMinimized] = useState(false);
  const [size, setSize] = useState({ width: DEFAULT_WIDTH, height: DEFAULT_HEIGHT });
  const [position, setPosition] = useState(() => ({
    x: typeof window !== "undefined" ? Math.max(16, window.innerWidth - DEFAULT_WIDTH - 24) : 24,
    y: typeof window !== "undefined" ? Math.max(16, window.innerHeight - DEFAULT_HEIGHT - 24) : 24,
  }));
  const dragOriginRef = useRef<{ startX: number; startY: number; x: number; y: number } | null>(
    null,
  );
  const resizeOriginRef = useRef<{
    startX: number;
    startY: number;
    width: number;
    height: number;
  } | null>(null);

  const handleDragStart = (event: React.PointerEvent<HTMLDivElement>) => {
    event.currentTarget.setPointerCapture(event.pointerId);
    dragOriginRef.current = {
      startX: event.clientX,
      startY: event.clientY,
      x: position.x,
      y: position.y,
    };
  };

  const handleDragMove = (event: React.PointerEvent<HTMLDivElement>) => {
    const origin = dragOriginRef.current;
    if (!origin) return;
    const maxX = Math.max(16, window.innerWidth - size.width - 8);
    const maxY = Math.max(16, window.innerHeight - 48);
    setPosition({
      x: Math.min(maxX, Math.max(8, origin.x + (event.clientX - origin.startX))),
      y: Math.min(maxY, Math.max(8, origin.y + (event.clientY - origin.startY))),
    });
  };

  const handleDragEnd = () => {
    dragOriginRef.current = null;
  };

  const handleResizeStart = (event: React.PointerEvent<HTMLDivElement>) => {
    event.stopPropagation();
    event.currentTarget.setPointerCapture(event.pointerId);
    resizeOriginRef.current = {
      startX: event.clientX,
      startY: event.clientY,
      width: size.width,
      height: size.height,
    };
  };

  const handleResizeMove = (event: React.PointerEvent<HTMLDivElement>) => {
    const origin = resizeOriginRef.current;
    if (!origin) return;
    const maxWidth = Math.max(MIN_WIDTH, window.innerWidth - position.x - 12);
    const maxHeight = Math.max(MIN_HEIGHT, window.innerHeight - position.y - 12);
    setSize({
      width: Math.min(
        maxWidth,
        Math.max(MIN_WIDTH, origin.width + (event.clientX - origin.startX)),
      ),
      height: Math.min(
        maxHeight,
        Math.max(MIN_HEIGHT, origin.height + (event.clientY - origin.startY)),
      ),
    });
  };

  const handleResizeEnd = () => {
    resizeOriginRef.current = null;
  };

  if (typeof document === "undefined") return null;

  return createPortal(
    <aside
      aria-label={gt`${{ title: htmlRender.title }} picture in picture`}
      className="fixed z-50 flex flex-col overflow-hidden rounded-xl border border-border bg-background shadow-2xl ring-1 ring-border/70"
      style={{
        left: position.x,
        top: position.y,
        width: size.width,
        height: minimized ? "auto" : size.height,
      }}
    >
      <div
        className="flex cursor-grab items-center justify-between gap-2 border-b border-border bg-muted/40 px-2.5 py-1.5 select-none active:cursor-grabbing"
        onPointerDown={handleDragStart}
        onPointerMove={handleDragMove}
        onPointerUp={handleDragEnd}
      >
        <div className="flex min-w-0 items-center gap-1.5">
          <GripHorizontalIcon className="size-3.5 shrink-0 text-muted-foreground" />
          <span className="truncate text-xs font-medium">{htmlRender.title}</span>
        </div>
        <div
          className="flex shrink-0 items-center gap-0.5"
          onPointerDown={(e) => e.stopPropagation()}
        >
          <Button
            size="icon-xs"
            variant="ghost"
            aria-label={minimized ? gt`Restore PiP window` : gt`Minimize PiP window`}
            title={minimized ? gt`Restore` : gt`Minimize`}
            onClick={() => setMinimized((prev) => !prev)}
          >
            <Minimize2Icon className="size-3" />
          </Button>
          <Button
            size="icon-xs"
            variant="ghost"
            aria-label={gt`Open full screen`}
            title={gt`Open full screen`}
            onClick={onExpandFullscreen}
          >
            <Maximize2Icon className="size-3" />
          </Button>
          <Button
            size="icon-xs"
            variant="ghost"
            aria-label={gt`Close PiP window`}
            title={gt`Close`}
            onClick={onClose}
          >
            <XIcon className="size-3.5" />
          </Button>
        </div>
      </div>

      {!minimized ? (
        <div className="relative min-h-0 flex-1">
          <HtmlRenderDocument
            src={src}
            title={htmlRender.title}
            threadRef={threadRef}
            className="block size-full"
            onDisplayModeChange={(mode) => {
              if (mode === "fullscreen") onExpandFullscreen();
              else if (mode === "inline") onClose();
            }}
          />
          <div
            aria-label={gt`Resize picture in picture`}
            className="absolute right-0 bottom-0 size-4 cursor-nwse-resize"
            onPointerDown={handleResizeStart}
            onPointerMove={handleResizeMove}
            onPointerUp={handleResizeEnd}
          >
            <span className="sr-only">
              <T>Resize window</T>
            </span>
          </div>
        </div>
      ) : null}
    </aside>,
    document.body,
  );
}
