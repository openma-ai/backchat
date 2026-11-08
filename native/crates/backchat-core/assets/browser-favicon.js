(async () => {
  const faviconUrl = __FAVICON_URL__;
  if (!faviconUrl) return null;
  if (/^data:image\//i.test(faviconUrl)) return faviconUrl;
  if (!/^https?:/i.test(faviconUrl)) return null;
  try {
    const response = await fetch(faviconUrl, { credentials: "include" });
    if (!response.ok) return null;
    const blob = await response.blob();
    if (blob.size <= 0 || blob.size > 256 * 1024) return null;
    const type = blob.type.startsWith("image/") ? blob.type : "image/x-icon";
    const safeBlob = blob.type === type ? blob : new Blob([blob], { type });
    return await new Promise((resolve) => {
      const reader = new FileReader();
      reader.onload = () => resolve(typeof reader.result === "string" ? reader.result : null);
      reader.onerror = () => resolve(null);
      reader.readAsDataURL(safeBlob);
    });
  } catch { return null; }
})()
