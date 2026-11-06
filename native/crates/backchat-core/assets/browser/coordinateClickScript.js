(() => {
    try {
      const x = "__X__";
      const y = "__Y__";
      const isVisibleClickCandidate = (candidate) => {
        if (
          !candidate ||
          candidate.nodeType !== 1 ||
          typeof candidate.getBoundingClientRect !== "function"
        ) {
          return false;
        }
        const style = window.getComputedStyle(candidate);
        if (style.visibility === "hidden" || style.display === "none" || style.pointerEvents === "none") {
          return false;
        }
        const rect = candidate.getBoundingClientRect();
        return rect.width > 0 && rect.height > 0;
      };
      const rectContainsPoint = (rect) =>
        x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom;
      const distanceToRect = (rect) => {
        const dx = x < rect.left ? rect.left - x : x > rect.right ? x - rect.right : 0;
        const dy = y < rect.top ? rect.top - y : y > rect.bottom ? y - rect.bottom : 0;
        return Math.hypot(dx, dy);
      };
      const interactableRank = (candidate) => {
        const tag = candidate.tagName.toLowerCase();
        const role = candidate.getAttribute("role") || "";
        return tag === "button" ||
          tag === "input" ||
          tag === "textarea" ||
          tag === "select" ||
          (tag === "a" && candidate.hasAttribute("href")) ||
          role === "button" ||
          role === "link" ||
          candidate.isContentEditable === true
          ? 0
          : 1;
      };
      const candidates = Array.from(document.querySelectorAll("*"))
        .filter(isVisibleClickCandidate);
      const containingElement = candidates.slice().reverse().find((candidate) =>
        rectContainsPoint(candidate.getBoundingClientRect())
      );
      const nearbyElement = candidates
        .map((candidate) => ({
          candidate,
          distance: distanceToRect(candidate.getBoundingClientRect()),
          rank: interactableRank(candidate),
        }))
        .filter((entry) => entry.distance <= 16)
        .sort((left, right) =>
          left.rank - right.rank || left.distance - right.distance
        )[0]?.candidate;
      const element = document.elementFromPoint(x, y) || Array.from(
        document.querySelectorAll("*"),
      ).reverse().find((candidate) => {
        const rect = candidate.getBoundingClientRect();
        return isVisibleClickCandidate(candidate) && rectContainsPoint(rect);
      }) || containingElement || nearbyElement;
      if (!element) {
        return { ok: false, error: "No element at coordinates: " + x + "," + y };
      }
      for (const type of ["mousedown", "mouseup", "click"]) {
        element.dispatchEvent(new MouseEvent(type, {
          bubbles: true,
          cancelable: true,
          clientX: x,
          clientY: y,
          button: 0,
        }));
      }
      return { ok: true };
    } catch (error) {
      return {
        ok: false,
        error: error instanceof Error ? error.message : String(error),
      };
    }
  })()