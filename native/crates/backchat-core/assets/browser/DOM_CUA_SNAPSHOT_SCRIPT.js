(() => {
  
  const normalizeDomCuaText = (value) =>
    String(value ?? "").replace(/\s+/g, " ").trim();
  const isDomCuaElement = (element) =>
    !!element && element.nodeType === 1;
  const isDomCuaVisible = (element) => {
    if (!isDomCuaElement(element)) return false;
    const style = window.getComputedStyle(element);
    if (style.visibility === "hidden" || style.display === "none") return false;
    const rect = element.getBoundingClientRect();
    return rect.width > 0 || rect.height > 0;
  };
  const domCuaText = (element) =>
    normalizeDomCuaText(element.innerText || element.textContent || element.value || "");
  const domCuaLabel = (element) =>
    element.getAttribute("aria-label") ||
    element.getAttribute("placeholder") ||
    element.getAttribute("title") ||
    "";
  const domCuaTag = (element) => element.tagName.toLowerCase();
  const isDomCuaInteractable = (element) => {
    const tag = domCuaTag(element);
    const role = element.getAttribute("role") || "";
    return (
      tag === "button" ||
      tag === "input" ||
      tag === "textarea" ||
      tag === "select" ||
      (tag === "a" && element.hasAttribute("href")) ||
      role === "button" ||
      role === "link" ||
      element.isContentEditable === true
    );
  };
  const domCuaElements = () =>
    Array.from(document.querySelectorAll("a[href], button, input, textarea, select, [role=button], [role=link], [contenteditable=true]"))
      .filter((element) => isDomCuaVisible(element) && isDomCuaInteractable(element));
  const escapeDomCuaAttr = (value) =>
    String(value).replace(/&/g, "&amp;").replace(/"/g, "&quot;").replace(/</g, "&lt;");
  const escapeDomCuaText = (value) =>
    String(value).replace(/&/g, "&amp;").replace(/</g, "&lt;");
  const domCuaMarkup = (element, index) => {
    const attrs = ["node_id=\"" + String(index + 1) + "\""];
    const label = domCuaLabel(element);
    if (label) attrs.push("aria-label=\"" + escapeDomCuaAttr(label) + "\"");
    if ("value" in element && element.value) {
      attrs.push("value=\"" + escapeDomCuaAttr(element.value) + "\"");
    }
    return "<" + domCuaTag(element) + " " + attrs.join(" ") + ">" +
      escapeDomCuaText(domCuaText(element)) +
      "</" + domCuaTag(element) + ">";
  };
  const domCuaElementByNodeId = (nodeId) => {
    const index = Number(nodeId) - 1;
    if (!Number.isInteger(index) || index < 0) {
      throw new Error("DOM CUA node_id must be a positive integer");
    }
    const element = domCuaElements()[index];
    if (!element) {
      throw new Error("No DOM CUA node matches node_id: " + String(nodeId));
    }
    return element;
  };

  return domCuaElements().map(domCuaMarkup).join("\n");
})()