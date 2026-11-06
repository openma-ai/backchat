function () {
  const doc = this.ownerDocument;
  doc.getElementById("__backchat-cdp-capture-overlay")?.remove();
  doc.getElementById("__backchat-cdp-capture-label")?.remove();
  return true;
}