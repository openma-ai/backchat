const ESC = "\u001b";
const C1_CSI = "\u009b";
const ERASE_TO_EOL = "\u001b[K";

/** Matches allowed SGR (`\x1b[...m`) or erase-in-line (`\x1b[0?K`, `\x1b[2K`) at `start`. */
function matchAllowedEscapeEnd(data: string, start: number): number {
  if (start + 2 >= data.length || data.charCodeAt(start + 1) !== 0x5b) {
    return -1;
  }

  const nextCode = data.charCodeAt(start + 2);
  if (nextCode === 0x4b) {
    return start + 3;
  }
  if (
    (nextCode === 0x30 || nextCode === 0x32) &&
    start + 3 < data.length &&
    data.charCodeAt(start + 3) === 0x4b
  ) {
    return start + 4;
  }

  let index = start + 2;
  while (index < data.length) {
    const code = data.charCodeAt(index);
    if ((code >= 0x30 && code <= 0x39) || code === 0x3b || code === 0x3a) {
      index += 1;
      continue;
    }
    if (code === 0x6d) {
      return index + 1;
    }
    return -1;
  }

  return -1;
}

function hasUnsupportedEscapeSequence(data: string): boolean {
  if (data.includes(C1_CSI)) {
    return true;
  }
  let idx = data.indexOf(ESC);
  while (idx !== -1) {
    const end = matchAllowedEscapeEnd(data, idx);
    if (end === -1) {
      return true;
    }
    idx = data.indexOf(ESC, end);
  }
  return false;
}

function visibleLength(segment: string): number {
  let idx = segment.indexOf(ESC);
  if (idx === -1) {
    return segment.length;
  }
  let visible = idx;
  while (idx < segment.length) {
    if (segment.charCodeAt(idx) === 0x1b) {
      const end = matchAllowedEscapeEnd(segment, idx);
      if (end !== -1) {
        idx = end;
        continue;
      }
    }
    visible += 1;
    idx += 1;
  }
  return visible;
}

function endsWithEraseToEol(segment: string): boolean {
  return (
    segment.endsWith("\u001b[K") || segment.endsWith("\u001b[0K") || segment.endsWith("\u001b[2K")
  );
}

function collapseLine(line: string): string {
  const firstCr = line.indexOf("\r");
  if (firstCr === -1) {
    return line;
  }

  // Fast path: require multiple `\r` characters (at least two) so plain CRLF
  // line endings, single leading `\r`, and single mid-line `\r` writes stay untouched.
  const lastCr = line.lastIndexOf("\r");
  if (firstCr === lastCr) {
    return line;
  }

  const startedWithCr = line.startsWith("\r");
  const endedWithCr = line.endsWith("\r");
  const segments = line.split("\r");

  let lastNonEmptyIndex = -1;
  for (let i = segments.length - 1; i >= 0; i -= 1) {
    if (segments[i]!.length > 0) {
      lastNonEmptyIndex = i;
      break;
    }
  }

  if (lastNonEmptyIndex === -1) {
    return "\r";
  }

  let maxOverwrittenVisibleLen = 0;
  let overwrittenCount = 0;
  for (let i = 0; i < lastNonEmptyIndex; i += 1) {
    const segment = segments[i]!;
    if (segment.length === 0) {
      continue;
    }
    overwrittenCount += 1;
    const len = visibleLength(segment);
    if (len > maxOverwrittenVisibleLen) {
      maxOverwrittenVisibleLen = len;
    }
  }

  const kept = segments[lastNonEmptyIndex]!;
  const prefix = startedWithCr ? "\r" : "";
  const suffix = endedWithCr ? "\r" : "";

  if (overwrittenCount === 0) {
    return `${prefix}${kept}${suffix}`;
  }

  const needsEraseTail =
    visibleLength(kept) < maxOverwrittenVisibleLen && !endsWithEraseToEol(kept);
  const eraseTail = needsEraseTail ? ERASE_TO_EOL : "";
  return `${prefix}${kept}${eraseTail}${suffix}`;
}

/**
 * Collapses redundant `\r`-separated in-place progress-bar overwrites within a
 * single PTY output burst while leaving CRLF lines, multiline logs, and
 * full-screen TUI escape sequences untouched.
 */
export function collapseCarriageReturnProgress(data: string): string {
  if (!data.includes("\r")) {
    return data;
  }
  if (hasUnsupportedEscapeSequence(data)) {
    return data;
  }

  if (!data.includes("\n")) {
    return collapseLine(data);
  }

  const lines = data.split("\n");
  let changed = false;
  for (let i = 0; i < lines.length; i += 1) {
    const original = lines[i]!;
    if (!original.includes("\r")) {
      continue;
    }
    const collapsed = collapseLine(original);
    if (collapsed !== original) {
      lines[i] = collapsed;
      changed = true;
    }
  }

  return changed ? lines.join("\n") : data;
}
