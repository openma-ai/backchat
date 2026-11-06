(() => {
    document.getElementById("__backchat-cdp-region-overlay")?.remove();
    const rect = __BACKCHAT_RECT__;
    const box = document.createElement("div");
    box.id = "__backchat-cdp-region-overlay";
    Object.assign(box.style, {
      position: "fixed",
      left: rect.x + "px",
      top: rect.y + "px",
      width: rect.width + "px",
      height: rect.height + "px",
      zIndex: "2147483647",
      pointerEvents: "none",
      border: "2px dashed #3b82f6",
      background: "rgba(59,130,246,.16)",
      boxSizing: "border-box",
    });
    const marker = document.createElement("span");
    marker.textContent = "1";
    Object.assign(marker.style, {
      position: "absolute",
      right: "-11px",
      bottom: "-11px",
      display: "grid",
      placeItems: "center",
      width: "22px",
      height: "22px",
      borderRadius: "999px",
      background: "#3b82f6",
      color: "white",
      border: "2px solid white",
      font: "600 12px/1 -apple-system, BlinkMacSystemFont, sans-serif",
      boxShadow: "0 2px 8px rgba(15,17,21,.24)",
    });
    box.append(marker);
    (document.body || document.documentElement).append(box);
    return new Promise((resolve) => {
      requestAnimationFrame(() => requestAnimationFrame(() => resolve({
        devicePixelRatio: window.devicePixelRatio || 1,
      })));
    });
  })()