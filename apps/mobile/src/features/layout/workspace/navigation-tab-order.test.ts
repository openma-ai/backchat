import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { describe, expect, it } from "vite-plus/test";
import {
  effectiveHiddenNavigationTabs,
  NAVIGATION_TAB_ORDER,
  visibleNavigationTabs,
} from "./navigation-tab-order";

describe("navigation tab order", () => {
  it("keeps the other shared entry available when its remembered holder is hidden", () => {
    const hidden = effectiveHiddenNavigationTabs(
      ["usage", "pullRequests"],
      "threads",
      "pullRequests",
    );
    expect(visibleNavigationTabs(undefined, hidden)).toEqual(["threads", "coordinate", "issues"]);
    const activeHidden = effectiveHiddenNavigationTabs(["issues"], "issues", "issues");
    expect(visibleNavigationTabs(undefined, activeHidden)).toEqual([
      "threads",
      "coordinate",
      "pullRequests",
      "usage",
    ]);
    expect(
      visibleNavigationTabs(
        undefined,
        effectiveHiddenNavigationTabs(["issues", "pullRequests"], "threads", "issues"),
      ),
    ).toEqual(["threads", "coordinate", "usage"]);
    expect(
      visibleNavigationTabs(undefined, effectiveHiddenNavigationTabs([], "threads", "issues")),
    ).toEqual(["threads", "coordinate", "issues", "usage"]);
  });

  it("registers every navigation tab in both iOS and Android native tab bars", () => {
    const mobileRoot = NodePath.resolve(import.meta.dirname, "../../../..");
    const iosSwift = NodeFS.readFileSync(
      NodePath.join(mobileRoot, "modules/t3-native-controls/ios/T3SidebarTabBarView.swift"),
      "utf8",
    );
    const androidKotlin = NodeFS.readFileSync(
      NodePath.join(
        mobileRoot,
        "modules/t3-native-controls/android/src/main/java/expo/modules/t3nativecontrols/T3WorkspaceNavigationModule.kt",
      ),
      "utf8",
    );
    for (const tab of NAVIGATION_TAB_ORDER) {
      expect(iosSwift).toContain(`"${tab}":`);
      expect(androidKotlin).toContain(`"${tab}" ->`);
    }
  });
});
