function () {
  const element = this;
  const doc = element.ownerDocument;
  const view = doc.defaultView || window;
  const truncate = (value, max) => {
    const text = String(value ?? "").replace(/\s+/g, " ").trim();
    return text.length > max ? text.slice(0, max - 1) + "..." : text;
  };
  const escapeCss = (value) => {
    try { return view.CSS.escape(value); }
    catch { return String(value).replace(/[^a-zA-Z0-9_-]/g, "\\$&"); }
  };
  const segmentFor = (node) => {
    if (node.id) return "#" + escapeCss(node.id);
    const testId = node.getAttribute("data-testid");
    if (testId) return '[data-testid="' + escapeCss(testId) + '"]';
    let segment = node.tagName.toLowerCase();
    const classes = Array.from(node.classList)
      .filter((name) => name.length > 0 && name.length <= 48)
      .slice(0, 2);
    if (classes.length > 0) {
      segment += classes.map((name) => "." + escapeCss(name)).join("");
    }
    const parent = node.parentElement;
    if (parent) {
      const siblings = Array.from(parent.children).filter(
        (sibling) => sibling.tagName === node.tagName,
      );
      if (siblings.length > 1) {
        segment += ":nth-of-type(" + (siblings.indexOf(node) + 1) + ")";
      }
    }
    return segment;
  };
  const selectorWithinRoot = (start) => {
    const parts = [];
    let node = start;
    while (node && node.nodeType === 1) {
      parts.unshift(segmentFor(node));
      if (node.id || node.hasAttribute("data-testid")) break;
      node = node.parentElement;
    }
    return parts.join(" > ");
  };
  const selectorFor = (start) => {
    const sections = [];
    let node = start;
    while (node && node.nodeType === 1) {
      sections.unshift(selectorWithinRoot(node));
      const root = node.getRootNode();
      node = root && root.host ? root.host : null;
    }
    return sections.filter(Boolean).join(" >>> ") || start.tagName.toLowerCase();
  };
  const domPathFor = (start) => {
    const parts = [];
    let node = start;
    while (node && node.nodeType === 1 && node !== doc.documentElement) {
      parts.unshift(node.tagName.toLowerCase());
      node = node.parentElement;
    }
    if (node === doc.documentElement) parts.unshift("html");
    return parts.join(" > ");
  };

  const blockedAttributes = new Set(["value", "srcdoc", "nonce", "integrity"]);
  const attributes = {};
  for (const attribute of Array.from(element.attributes).slice(0, 24)) {
    if (blockedAttributes.has(attribute.name.toLowerCase())) continue;
    attributes[attribute.name] = truncate(attribute.value, 300);
  }
  const clone = element.cloneNode(true);
  if (clone instanceof view.HTMLElement) {
    const formNodes = [clone, ...clone.querySelectorAll("input, textarea, select, option")];
    for (const formNode of formNodes) {
      formNode.removeAttribute("value");
      formNode.removeAttribute("checked");
      formNode.removeAttribute("selected");
    }
  }
  const isPassword = element instanceof view.HTMLInputElement && element.type === "password";
  const text = isPassword ? "" : truncate(element.innerText || element.textContent, 1200);
  const rect = element.getBoundingClientRect();
  const computed = view.getComputedStyle(element);
  const computedStyles = {
    color: computed.color,
    background: computed.backgroundColor,
    opacity: computed.opacity,
    "font-family": computed.fontFamily,
    "font-size": computed.fontSize,
    "font-weight": computed.fontWeight,
    "line-height": computed.lineHeight,
    "border-radius": computed.borderRadius,
  };
  return {
    url: truncate(view.location.href, 2048),
    title: truncate(doc.title, 300),
    selector: selectorFor(element),
    dom_path: domPathFor(element),
    tag_name: element.tagName.toLowerCase(),
    ...(element.id ? { id: truncate(element.id, 200) } : {}),
    class_names: Array.from(element.classList).slice(0, 16).map((name) => truncate(name, 120)),
    ...(element.getAttribute("role") ? { role: truncate(element.getAttribute("role"), 120) } : {}),
    ...(element.getAttribute("aria-label") ? { aria_label: truncate(element.getAttribute("aria-label"), 300) } : {}),
    ...(text ? { text } : {}),
    attributes,
    ...(clone instanceof view.HTMLElement ? { outer_html: truncate(clone.outerHTML, 4000) } : {}),
    computed_styles: computedStyles,
    rect: {
      x: Math.round(rect.x * 100) / 100,
      y: Math.round(rect.y * 100) / 100,
      width: Math.round(rect.width * 100) / 100,
      height: Math.round(rect.height * 100) / 100,
    },
    viewport: {
      width: view.innerWidth,
      height: view.innerHeight,
      device_pixel_ratio: view.devicePixelRatio || 1,
    },
  };
}