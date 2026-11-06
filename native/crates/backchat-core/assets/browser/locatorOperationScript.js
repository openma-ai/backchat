(() => {
    const __backchatLocator = "__LOCATOR__";
    const __backchatOperation = "__OPERATION__";
    const __backchatOperationArgs = "__ARGS__";
    
  const normalizeLocatorText = (value) =>
    String(value ?? "").replace(/\s+/g, " ").trim();
  const locatorTextMatches = (actual, expected, exact) => {
    const normalizedActual = normalizeLocatorText(actual).toLowerCase();
    const normalizedExpected = normalizeLocatorText(expected).toLowerCase();
    return exact
      ? normalizedActual === normalizedExpected
      : normalizedActual.includes(normalizedExpected);
  };
  const locatorElementText = (element) =>
    normalizeLocatorText(element.innerText || element.textContent || "");
  const isLocatorElement = (element) =>
    !!element && element.nodeType === 1;
  const isLocatorVisible = (element) => {
    if (!isLocatorElement(element)) return false;
    const style = (element.ownerDocument?.defaultView || window).getComputedStyle(element);
    if (style.visibility === "hidden" || style.display === "none") return false;
    const rect = element.getBoundingClientRect();
    return rect.width > 0 || rect.height > 0 || locatorElementText(element).length > 0;
  };
  const leafMatches = (elements, predicate) => {
    const matched = elements.filter((element) => isLocatorVisible(element) && predicate(element));
    return matched.filter((element) =>
      !matched.some((candidate) => candidate !== element && element.contains(candidate))
    );
  };
  const allLocatorElements = (rootDocument) => {
    const seen = new Set();
    const elements = [];
    const visit = (element) => {
      if (!isLocatorElement(element) || seen.has(element)) return;
      seen.add(element);
      elements.push(element);
      const shadowRoot = element.shadowRoot;
      if (shadowRoot && typeof shadowRoot.querySelectorAll === "function") {
        for (const shadowElement of Array.from(shadowRoot.querySelectorAll("*"))) {
          visit(shadowElement);
        }
      }
    };
    for (const element of Array.from(rootDocument.querySelectorAll("body *"))) {
      visit(element);
    }
    return elements;
  };
  const queryLocatorElements = (rootDocument, selector) =>
    allLocatorElements(rootDocument).filter((element) => {
      try {
        return typeof element.matches === "function" && element.matches(selector);
      } catch {
        return false;
      }
    });
  const locatorElementById = (rootDocument, id) =>
    allLocatorElements(rootDocument).find((candidate) => candidate.getAttribute("id") === id);
  const implicitRole = (element) => {
    const role = element.getAttribute("role");
    if (role) return role;
    const tag = element.tagName.toLowerCase();
    if (tag === "button") return "button";
    if (tag === "a" && element.hasAttribute("href")) return "link";
    if (tag === "textarea") return "textbox";
    if (tag === "select") return "combobox";
    if (tag === "img") return "img";
    if (tag === "input") {
      const type = (element.getAttribute("type") || "text").toLowerCase();
      if (type === "button" || type === "submit" || type === "reset") return "button";
      if (type === "checkbox") return "checkbox";
      if (type === "radio") return "radio";
      if (type === "range") return "slider";
      return "textbox";
    }
    return "";
  };
  const accessibleName = (element, rootDocument) => {
    const ariaLabel = element.getAttribute("aria-label");
    if (ariaLabel) return ariaLabel;
    const labelledBy = element.getAttribute("aria-labelledby");
    if (labelledBy) {
      return labelledBy
        .split(/\s+/)
        .map((id) => {
          const label = locatorElementById(rootDocument, id);
          return label?.innerText || label?.textContent || "";
        })
        .join(" ");
    }
    if ("value" in element && element.value) return element.value;
    const alt = element.getAttribute("alt");
    if (alt) return alt;
    return locatorElementText(element);
  };
  const controlForLabel = (label, rootDocument) => {
    if (label.control) return label.control;
    const id = label.getAttribute("for");
    if (id) return locatorElementById(rootDocument, id);
    return label.querySelector("input, textarea, select, button, [contenteditable=true]");
  };
  function resolveBackchatLocator(locator, rootDocument = document) {
    if (!locator || typeof locator !== "object") {
      throw new Error("Locator must be an object");
    }
    if (locator.kind === "css") {
      return queryLocatorElements(rootDocument, locator.selector);
    }
    if (locator.kind === "testId") {
      return queryLocatorElements(rootDocument, "[data-testid], [data-test-id], [data-test]")
        .filter((element) =>
          element.getAttribute("data-testid") === locator.value ||
          element.getAttribute("data-test-id") === locator.value ||
          element.getAttribute("data-test") === locator.value
        );
    }
    if (locator.kind === "text") {
      return leafMatches(allLocatorElements(rootDocument), (element) =>
        locatorTextMatches(locatorElementText(element), locator.value, locator.exact === true)
      );
    }
    if (locator.kind === "label") {
      const controls = queryLocatorElements(rootDocument, "label")
        .filter((label) =>
          locatorTextMatches(locatorElementText(label), locator.value, locator.exact === true)
        )
        .map((label) => controlForLabel(label, rootDocument))
        .filter(Boolean);
      const ariaControls = queryLocatorElements(rootDocument, "input, textarea, select, button, [contenteditable=true]")
        .filter((element) => {
          const label = element.getAttribute("aria-label") || element.getAttribute("placeholder") || "";
          return locatorTextMatches(label, locator.value, locator.exact === true);
        });
      return [...controls, ...ariaControls];
    }
    if (locator.kind === "role") {
      return allLocatorElements(rootDocument).filter((element) => {
        if (!isLocatorVisible(element)) return false;
        if (implicitRole(element) !== locator.role) return false;
        if (!locator.name) return true;
        return locatorTextMatches(accessibleName(element, rootDocument), locator.name, locator.exact === true);
      });
    }
    if (locator.kind === "frame") {
      const frame = targetLocatorElement(resolveBackchatLocator(locator.frame, rootDocument), locator.frame);
      const frameDocument = frame.contentDocument;
      if (!frameDocument) {
        throw new Error("Frame locator target is not accessible");
      }
      return resolveBackchatLocator(locator.locator, frameDocument);
    }
    throw new Error("Unsupported locator kind: " + String(locator.kind));
  }
  function locatorTargetIndex(locator) {
    if (!locator || locator.index === undefined) return null;
    if (!Number.isInteger(locator.index) || locator.index < 0) {
      throw new Error("locator.index must be a non-negative integer");
    }
    return locator.index;
  }
  function targetLocatorElement(elements, locator) {
    const index = locatorTargetIndex(locator);
    if (index !== null) {
      const element = elements[index];
      if (!element) {
        throw new Error("No element matches locator index " + index + ": " + JSON.stringify(locator));
      }
      return element;
    }
    if (elements.length === 0) {
      throw new Error("No element matches locator: " + JSON.stringify(locator));
    }
    if (elements.length > 1) {
      throw new Error("Locator matched " + elements.length + " elements; pass locator.index after count to disambiguate: " + JSON.stringify(locator));
    }
    return elements[0];
  }

    const elements = resolveBackchatLocator(__backchatLocator);
    if (__backchatOperation === "count") return elements.length;
    const element = targetLocatorElement(elements, __backchatLocator);
    if (__backchatOperation === "innerText") {
      return element.innerText || element.textContent || "";
    }
    if (__backchatOperation === "attribute") {
      return element.getAttribute(__backchatOperationArgs[0]);
    }
    if (__backchatOperation === "click") {
      element.scrollIntoView({ block: "center", inline: "center" });
      element.click();
      return null;
    }
    if (__backchatOperation === "fill") {
      element.focus();
      const text = __backchatOperationArgs[0];
      if ("value" in element) {
        element.value = text;
        element.dispatchEvent(new Event("input", { bubbles: true }));
        element.dispatchEvent(new Event("change", { bubbles: true }));
      } else {
        element.textContent = text;
        element.dispatchEvent(new InputEvent("input", {
          bubbles: true,
          inputType: "insertText",
          data: text
        }));
      }
      return null;
    }
    if (__backchatOperation === "press") {
      element.focus();
      const key = __backchatOperationArgs[0];
      for (const type of ["keydown", "keyup"]) {
        element.dispatchEvent(new KeyboardEvent(type, {
          bubbles: true,
          cancelable: true,
          key
        }));
      }
      return null;
    }
    if (__backchatOperation === "setChecked") {
      if (!("checked" in element)) {
        throw new Error("Locator target is not checkable");
      }
      element.checked = __backchatOperationArgs[0] === true;
      element.dispatchEvent(new Event("input", { bubbles: true }));
      element.dispatchEvent(new Event("change", { bubbles: true }));
      return null;
    }
    if (__backchatOperation === "selectOption") {
      if (String(element.tagName || "").toLowerCase() !== "select") {
        throw new Error("Locator target is not a select element");
      }
      const values = __backchatOperationArgs[0];
      const selectedValues = Array.isArray(values) ? values.map(String) : [String(values)];
      for (const option of element.options) {
        option.selected = selectedValues.includes(option.value);
      }
      if (!element.multiple) {
        element.value = selectedValues[0] || "";
      }
      element.dispatchEvent(new Event("input", { bubbles: true }));
      element.dispatchEvent(new Event("change", { bubbles: true }));
      return null;
    }
    throw new Error("Unsupported locator operation: " + String(__backchatOperation));
  })()