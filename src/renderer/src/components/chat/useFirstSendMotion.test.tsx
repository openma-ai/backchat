/** @vitest-environment happy-dom */
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { animateFirstSend, useFirstSendMotion } from "./useFirstSendMotion";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let rect: DOMRect;
let media: MediaQueryList;
let visibility: DocumentVisibilityState;
let intersection: IntersectionObserverCallback;
let disconnect: ReturnType<typeof vi.fn>;
let animations: (EventTarget & { cancel: ReturnType<typeof vi.fn> })[];
let animate: ReturnType<typeof vi.fn<HTMLElement["animate"]>>;
const roots: Root[] = [];
function geometry(top = 500, left = 20) {
  return { top, left, bottom: top + 100, right: left + 600, width: 600, height: 100 } as DOMRect;
}
function element() {
  const node = document.createElement("div");
  document.body.appendChild(node);
  return node;
}
function mount() {
  const root = createRoot(element());
  roots.push(root);
  return root;
}

beforeEach(() => {
  vi.useFakeTimers();
  rect = geometry();
  visibility = "visible";
  media = Object.assign(new EventTarget(), { matches: false }) as MediaQueryList;
  vi.stubGlobal("matchMedia", () => media);
  vi.spyOn(document, "visibilityState", "get").mockImplementation(() => visibility);
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(() => rect);
  disconnect = vi.fn();
  vi.stubGlobal("IntersectionObserver", class {
    constructor(callback: IntersectionObserverCallback) { intersection = callback; }
    observe = vi.fn();
    disconnect = disconnect;
  });
  animations = [];
  animate = vi.fn<HTMLElement["animate"]>(() => {
    const animation = Object.assign(new EventTarget(), { cancel: vi.fn() });
    animations.push(animation);
    return animation as unknown as Animation;
  });
  vi.stubGlobal("Animation", EventTarget);
  vi.spyOn(HTMLElement.prototype, "animate").mockImplementation(animate);
});
afterEach(() => {
  for (const root of roots.splice(0)) act(() => root.unmount());
  vi.runAllTimers();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  document.body.replaceChildren();
});

describe("first-send geometry animation", () => {
  it("FLIPs the committed composer using translate3d and the shared duration token", () => {
    const node = element();
    node.style.setProperty("--dur-slow", "240ms");
    animateFirstSend(node, { left: 40, top: 450 });
    expect(animate).toHaveBeenCalledWith([
      { transform: "translate3d(20px, -50px, 0)" },
      { transform: "translate3d(0, 0, 0)" },
    ], { duration: 240, easing: "cubic-bezier(0.4, 0, 0.2, 1)" });
    expect(node.style.willChange).toBe("transform");
    animations[0].dispatchEvent(new Event("finish"));
    expect(node.style.willChange).toBe("");
    expect(disconnect).toHaveBeenCalledOnce();
  });

  it("gives an unchanged bottom-docked composer a small iOS-like resting settle", () => {
    animateFirstSend(element(), rect);
    expect(animate).toHaveBeenCalledWith([
      { transform: "translate3d(0px, 6px, 0)" },
      { transform: "translate3d(0, 0, 0)" },
    ], { duration: 220, easing: "cubic-bezier(0.32, 0.72, 0, 1)" });
  });

  it.each(["reduced", "hidden", "offscreen", "detached", "unsupported"])("skips %s animations", (reason) => {
    const node = element();
    if (reason === "reduced") Object.assign(media, { matches: true });
    if (reason === "hidden") visibility = "hidden";
    if (reason === "offscreen") rect = geometry(-200);
    if (reason === "detached") node.remove();
    if (reason === "unsupported") Object.defineProperty(node, "animate", { value: undefined });
    animateFirstSend(node, rect);
    expect(animate).not.toHaveBeenCalled();
    expect(node.style.willChange).toBe("");
  });

  it.each(["hidden", "offscreen", "reduced", "cancel", "timeout", "unmount"])("cleans up on %s without stuck will-change", (reason) => {
    const node = element();
    node.style.willChange = "opacity";
    const cancel = animateFirstSend(node, rect);
    if (reason === "hidden") {
      visibility = "hidden";
      document.dispatchEvent(new Event("visibilitychange"));
    }
    if (reason === "offscreen") intersection([{ isIntersecting: false } as IntersectionObserverEntry], {} as IntersectionObserver);
    if (reason === "reduced") {
      Object.assign(media, { matches: true });
      media.dispatchEvent(new Event("change"));
    }
    if (reason === "cancel") animations[0].dispatchEvent(new Event("cancel"));
    if (reason === "timeout") vi.advanceTimersByTime(300);
    if (reason === "unmount") cancel();
    expect(animations[0].cancel).toHaveBeenCalledOnce();
    expect(node.style.willChange).toBe("opacity");
    expect(disconnect).toHaveBeenCalledOnce();
    cancel();
    expect(animations[0].cancel).toHaveBeenCalledOnce();
  });

  it("restores styles when WAAPI fails", () => {
    const node = element();
    animate.mockImplementation(() => { throw new Error("unavailable timeline"); });
    animateFirstSend(node, rect);
    expect(node.style.willChange).toBe("");
  });
});

let capture: () => void;
function Composer({ id, hasMessages = false, side = false }: { id: string; hasMessages?: boolean; side?: boolean }) {
  const motion = useFirstSendMotion(id, hasMessages, side ? "side" : "main");
  capture = motion.captureFirstSend;
  return <div ref={motion.composerRef}>Composer</div>;
}

describe("first-send route handoff", () => {
  it("carries geometry across the NewChatPage -> ChatView remount exactly once", () => {
    const home = mount();
    act(() => home.render(<Composer id="route-handoff" />));
    capture();
    act(() => home.unmount());
    roots.splice(roots.indexOf(home), 1);
    rect = geometry(550);
    const chat = mount();
    act(() => chat.render(<Composer id="route-handoff" hasMessages />));
    expect(animate).toHaveBeenCalledOnce();
    expect((animate.mock.calls[0][0] as Keyframe[])[0].transform).toBe("translate3d(0px, -50px, 0)");
    act(() => chat.render(<Composer id="route-handoff" hasMessages />));
    capture(); // A second send must not replay the first-send motion.
    act(() => chat.render(<Composer id="route-handoff" hasMessages />));
    expect(animate).toHaveBeenCalledOnce();
    expect(animations[0].cancel).not.toHaveBeenCalled();
    act(() => chat.unmount());
    roots.splice(roots.indexOf(chat), 1);
    expect(animations[0].cancel).toHaveBeenCalledOnce();
  });

  it("animates the in-place empty -> first-message transition, not history hydration", () => {
    const chat = mount();
    act(() => chat.render(<Composer id="in-place" />));
    capture();
    act(() => chat.render(<Composer id="in-place" hasMessages />));
    expect(animate).toHaveBeenCalledOnce();
    act(() => chat.render(<Composer id="existing-history" hasMessages />));
    expect(animate).toHaveBeenCalledOnce();
    expect(animations[0].cancel).toHaveBeenCalledOnce();
  });

  it("isolates sessions and side surfaces and expires rejected submissions", () => {
    const root = mount();
    act(() => root.render(<Composer id="isolated" />));
    capture();
    act(() => root.render(<Composer id="another-session" hasMessages />));
    act(() => root.render(<Composer id="isolated" hasMessages side />));
    expect(animate).not.toHaveBeenCalled();
    vi.advanceTimersByTime(2000);
    act(() => root.render(<Composer id="isolated" hasMessages />));
    expect(animate).not.toHaveBeenCalled();
  });
});
