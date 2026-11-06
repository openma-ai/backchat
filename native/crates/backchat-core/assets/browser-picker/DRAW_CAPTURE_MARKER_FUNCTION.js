function (labelText) {
  const doc = this.ownerDocument;
  const view = doc.defaultView || window;
  doc.getElementById("__backchat-cdp-capture-overlay")?.remove();
  const rect = this.getBoundingClientRect();
  const box = doc.createElement("div");
  box.id = "__backchat-cdp-capture-overlay";
  Object.assign(box.style, {
    position: "fixed",
    left: rect.left + "px",
    top: rect.top + "px",
    width: rect.width + "px",
    height: rect.height + "px",
    zIndex: "2147483646",
    pointerEvents: "none",
    border: "2px solid #3b82f6",
    background: "rgba(59,130,246,.16)",
    borderRadius: "4px",
    boxSizing: "border-box",
    boxShadow: "0 0 0 1px rgba(255,255,255,.85), 0 4px 12px rgba(15,17,21,.20)",
  });
  const marker = doc.createElement("span");
  marker.textContent = "1";
  Object.assign(marker.style, {
    position: "absolute",
    right: "-11px",
    top: "-11px",
    display: "grid",
    placeItems: "center",
    width: "22px",
    height: "22px",
    borderRadius: "999px",
    background: "#3b82f6",
    color: "white",
    border: "2px solid white",
    font: "600 12px/1 -apple-system, BlinkMacSystemFont, sans-serif",
    boxShadow: "0 2px 8px rgba(15,17,21,.25)",
  });
  box.append(marker);
  const label = doc.createElement("div");
  label.textContent = labelText;
  Object.assign(label.style, {
    position: "fixed",
    left: Math.max(8, Math.min(rect.left, view.innerWidth - 428)) + "px",
    top: Math.max(8, rect.top >= 34 ? rect.top - 30 : Math.min(view.innerHeight - 30, rect.bottom + 6)) + "px",
    zIndex: "2147483647",
    pointerEvents: "none",
    maxWidth: "min(420px, calc(100vw - 16px))",
    padding: "5px 7px",
    borderRadius: "5px",
    color: "white",
    background: "rgba(15,17,21,.92)",
    font: "500 11px/1.25 ui-monospace, SFMono-Regular, Menlo, monospace",
    whiteSpace: "nowrap",
    overflow: "hidden",
    textOverflow: "ellipsis",
    boxShadow: "0 3px 12px rgba(15,17,21,.25)",
  });
  (doc.body || doc.documentElement).append(box, label);
  box.dataset.labelId = "__backchat-cdp-capture-label";
  label.id = "__backchat-cdp-capture-label";
  return new Promise((resolve) => {
    view.requestAnimationFrame(() => {
      view.requestAnimationFrame(() => resolve(true));
    });
  });
}