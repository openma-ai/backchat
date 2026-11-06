(() => {
  const assets = [];
  const push = (element, rawUrl, type, extra = {}) => {
    if (!rawUrl) return;
    try {
      assets.push({
        url: new URL(rawUrl, document.baseURI).href,
        type,
        tagName: element.tagName.toLowerCase(),
        ...extra,
      });
    } catch {
      // Ignore malformed resource URLs.
    }
  };
  for (const script of document.querySelectorAll("script[src]")) {
    push(script, script.getAttribute("src"), "script");
  }
  for (const link of document.querySelectorAll("link[href]")) {
    const rel = link.getAttribute("rel") || "";
    const as = link.getAttribute("as") || "";
    const type = rel.includes("stylesheet")
      ? "stylesheet"
      : as === "font"
        ? "font"
        : "other";
    push(link, link.getAttribute("href"), type, { rel });
  }
  for (const img of document.querySelectorAll("img[src], source[src], video[src], audio[src]")) {
    const tagName = img.tagName.toLowerCase();
    const type = tagName === "img" || tagName === "source" ? "image" : "media";
    push(img, img.getAttribute("src"), type);
  }
  return assets;
})()