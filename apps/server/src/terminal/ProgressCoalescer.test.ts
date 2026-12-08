import { describe, expect, it } from "vite-plus/test";

import { collapseCarriageReturnProgress } from "./ProgressCoalescer.ts";

describe("collapseCarriageReturnProgress", () => {
  it("returns chunks without carriage returns untouched", () => {
    const input = "line 1\nline 2\nplain text without cr";
    expect(collapseCarriageReturnProgress(input)).toBe(input);
  });

  it("preserves CRLF line endings untouched", () => {
    expect(collapseCarriageReturnProgress("ready\r\n")).toBe("ready\r\n");
    expect(collapseCarriageReturnProgress("\r\n")).toBe("\r\n");
    expect(collapseCarriageReturnProgress("line 1\r\nline 2\r\nline 3\r\n")).toBe(
      "line 1\r\nline 2\r\nline 3\r\n",
    );
  });

  it("preserves single carriage returns (leading, trailing, or mid-line) untouched", () => {
    expect(collapseCarriageReturnProgress("\rProgress: 10%")).toBe("\rProgress: 10%");
    expect(collapseCarriageReturnProgress("\rProgress: 10%\r")).toBe("\rProgress: 10%\r");
    expect(collapseCarriageReturnProgress("😀\rEND")).toBe("😀\rEND");
  });

  it("collapses multiple carriage-return overwrites to the final non-empty update", () => {
    expect(
      collapseCarriageReturnProgress("Downloading 1%\rDownloading 50%\rDownloading 100%"),
    ).toBe("Downloading 100%");
  });

  it("preserves leading and trailing carriage returns when collapsing", () => {
    expect(collapseCarriageReturnProgress("\rStep 1\rStep 2\rStep 3")).toBe("\rStep 3");
    expect(collapseCarriageReturnProgress("Step 1\rStep 2\rStep 3\r\n")).toBe("Step 3\r\n");
    expect(collapseCarriageReturnProgress("\rStep 1\rStep 2\rStep 3\r\n")).toBe("\rStep 3\r\n");
    expect(collapseCarriageReturnProgress("\rStep 1\rStep 2\r")).toBe("\rStep 2\r");
  });

  it("appends erase-to-EOL when the final update is visibly shorter than an overwritten frame", () => {
    expect(
      collapseCarriageReturnProgress("Downloading 10%\rDownloading 100% [##########]\rDone"),
    ).toBe("Done\u001b[K");

    expect(collapseCarriageReturnProgress("\rDownloading 100% [##########]\rDone")).toBe(
      "\rDone\u001b[K",
    );

    expect(collapseCarriageReturnProgress("\rDownloading 100% [##########]\rDone\r\n")).toBe(
      "\rDone\u001b[K\r\n",
    );
  });

  it("computes visible lengths ignoring SGR sequences and avoids duplicate erase-to-EOL", () => {
    expect(
      collapseCarriageReturnProgress(
        "\r\u001b[33mDownloading 100%\u001b[0m\r\u001b[32mDone\u001b[0m",
      ),
    ).toBe("\r\u001b[32mDone\u001b[0m\u001b[K");

    // Equal/longer visible length with SGR does not need erase tail.
    expect(
      collapseCarriageReturnProgress("\r\u001b[33mStep 1\u001b[0m\r\u001b[32mStep 100\u001b[0m"),
    ).toBe("\r\u001b[32mStep 100\u001b[0m");

    // Already ends with \x1b[K / \x1b[0K / \x1b[2K -> do not duplicate.
    expect(collapseCarriageReturnProgress("\rLong progress bar\rDone\u001b[K")).toBe(
      "\rDone\u001b[K",
    );
    expect(collapseCarriageReturnProgress("\rLong progress bar\rDone\u001b[0K")).toBe(
      "\rDone\u001b[0K",
    );
    expect(collapseCarriageReturnProgress("\rLong progress bar\r\u001b[2K")).toBe("\r\u001b[2K");
  });

  it("preserves multiline logs while folding embedded progress-bar lines", () => {
    const input = [
      "Starting build\r",
      "Compiling 1/100\rCompiling 2/100\rCompiling 100/100\r",
      "Finishing very long step...\rOK\r",
      "Build complete\r",
      "",
    ].join("\n");

    const expected = [
      "Starting build\r",
      "Compiling 100/100\r",
      "OK\u001b[K\r",
      "Build complete\r",
      "",
    ].join("\n");

    expect(collapseCarriageReturnProgress(input)).toBe(expected);
  });

  it("leaves full-screen TUI and non-trivial escape sequences untouched", () => {
    const altScreen = "\u001b[?1049hfoo\rbar\u001b[?1049l";
    expect(collapseCarriageReturnProgress(altScreen)).toBe(altScreen);

    const cursorUp = "line1\rline2\u001b[1Aline3";
    expect(collapseCarriageReturnProgress(cursorUp)).toBe(cursorUp);

    const oscTitle = "\u001b]0;htop\u0007frame1\rframe2";
    expect(collapseCarriageReturnProgress(oscTitle)).toBe(oscTitle);

    const truncatedEsc = "frame1\rframe2\u001b[";
    expect(collapseCarriageReturnProgress(truncatedEsc)).toBe(truncatedEsc);

    const eraseToStart = "frame1\r\u001b[1Kframe2";
    expect(collapseCarriageReturnProgress(eraseToStart)).toBe(eraseToStart);

    const c1Csi = "frame1\r\u009b2Jframe2";
    expect(collapseCarriageReturnProgress(c1Csi)).toBe(c1Csi);
  });
});
