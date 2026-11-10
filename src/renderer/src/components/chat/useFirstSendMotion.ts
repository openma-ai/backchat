import { useCallback, useLayoutEffect, useRef } from "react";

const FLIP_EASING = "cubic-bezier(0.4, 0, 0.2, 1)";
const RESTING_EASING = "cubic-bezier(0.32, 0.72, 0, 1)";
const CAPTURE_LIFETIME_MS = 2000;
type ComposerRect = Pick<DOMRect, "left" | "top">;

// Only geometry crosses NewChatPage -> ChatView, never a DOM node or draft
// text. Entries expire so rejected submissions/navigation cannot replay later.
const pending = new Map<string, { rect: ComposerRect; timer: ReturnType<typeof setTimeout> }>();

function isVisible(element: HTMLElement): boolean {
  const rect = element.getBoundingClientRect();
  return element.isConnected && rect.width > 0 && rect.height > 0 &&
    rect.bottom > 0 && rect.right > 0 &&
    rect.top < window.innerHeight && rect.left < window.innerWidth;
}

/** T3-inspired FLIP, without moving Backchat's already bottom-docked hero.
 * Natural layout is always authoritative: no persistent transform or height. */
export function animateFirstSend(element: HTMLElement, first: ComposerRect): () => void {
  const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
  if (reducedMotion.matches || document.visibilityState === "hidden" ||
    !isVisible(element) || typeof element.animate !== "function") return () => {};

  const last = element.getBoundingClientRect();
  const x = first.left - last.left;
  const y = first.top - last.top;
  const moved = Math.abs(x) >= 0.5 || Math.abs(y) >= 0.5;
  // Most sends are docked -> docked. A small resting settle still gives the
  // cleared composer continuity, even for a single-line prompt of equal height.
  const frames = [
    { transform: `translate3d(${moved ? x : 0}px, ${moved ? y : 6}px, 0)` },
    { transform: "translate3d(0, 0, 0)" },
  ];
  const token = getComputedStyle(element).getPropertyValue("--dur-slow").trim();
  const parsed = Number.parseFloat(token);
  const duration = Number.isFinite(parsed) && parsed > 0
    ? parsed * (token.endsWith("ms") ? 1 : 1000) : 220;
  const previousWillChange = element.style.willChange;
  element.style.willChange = "transform";
  let animation: Animation;
  try {
    animation = element.animate(frames, { duration, easing: moved ? FLIP_EASING : RESTING_EASING });
  } catch {
    element.style.willChange = previousWillChange;
    return () => {};
  }
  let cleaned = false;
  let observer: IntersectionObserver | undefined;
  let timeout: ReturnType<typeof setTimeout> | undefined;
  const cleanup = () => {
    if (cleaned) return;
    cleaned = true;
    observer?.disconnect();
    clearTimeout(timeout);
    document.removeEventListener("visibilitychange", checkVisibility);
    reducedMotion.removeEventListener("change", checkVisibility);
    animation.removeEventListener("finish", cleanup);
    animation.removeEventListener("cancel", cleanup);
    animation.cancel();
    element.style.willChange = previousWillChange;
  };
  const checkVisibility = () => {
    if (document.visibilityState === "hidden" || reducedMotion.matches || !isVisible(element)) cleanup();
  };
  if (typeof IntersectionObserver !== "undefined") {
    observer = new IntersectionObserver((entries) => {
      if (entries.some((entry) => !entry.isIntersecting)) cleanup();
    });
    observer.observe(element);
  }
  document.addEventListener("visibilitychange", checkVisibility);
  reducedMotion.addEventListener("change", checkVisibility);
  animation.addEventListener("finish", cleanup);
  animation.addEventListener("cancel", cleanup);
  // A suspended document timeline must not retain will-change indefinitely.
  timeout = setTimeout(cleanup, duration + 80);
  return cleanup;
}

export function useFirstSendMotion(
  sessionId: string | undefined,
  hasMessages: boolean,
  surface: "main" | "side" = "main",
) {
  const composerRef = useRef<HTMLDivElement>(null);
  const cancelRef = useRef<(() => void) | null>(null);
  const key = sessionId ? `${surface}:${sessionId}` : undefined;
  const captureFirstSend = useCallback(() => {
    const element = composerRef.current;
    if (!key || hasMessages || !element) return;
    const old = pending.get(key);
    if (old) clearTimeout(old.timer);
    pending.delete(key);
    if (window.matchMedia("(prefers-reduced-motion: reduce)").matches ||
      document.visibilityState === "hidden" || !isVisible(element)) return;
    const { left, top } = element.getBoundingClientRect();
    pending.set(key, {
      rect: { left, top },
      timer: setTimeout(() => pending.delete(key), CAPTURE_LIFETIME_MS),
    });
  }, [hasMessages, key]);

  useLayoutEffect(() => () => {
    cancelRef.current?.();
    cancelRef.current = null;
  }, [key]);

  // The composer slot may be reparented from the empty surface into the feed.
  // Measure the committed destination before paint, including route remounts.
  useLayoutEffect(() => {
    if (!key || !hasMessages || !composerRef.current) return;
    const first = pending.get(key);
    if (!first) return;
    clearTimeout(first.timer);
    pending.delete(key);
    cancelRef.current?.();
    cancelRef.current = animateFirstSend(composerRef.current, first.rect);
  });

  return { composerRef, captureFirstSend };
}
