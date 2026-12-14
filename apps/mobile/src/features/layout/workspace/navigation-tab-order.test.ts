import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { describe, expect, it } from "vite-plus/test";
import {
  effectiveHiddenNavigationTabs,
  NAVIGATION_TAB_ORDER,
  resolveHiddenNavigationTabs,
  resolveNavigationTabOrder,
  resolveSelectedNavigationTab,
  visibleNavigationTabs,
  type NavigationTab,
} from "./navigation-tab-order";
import { initialWorkspaceTabsState, workspaceTabsReducer } from "./workspace-tabs-state";

describe("navigation tab order", () => {
  it("keeps the other shared entry available when its remembered holder is hidden", () => {
    const hidden = effectiveHiddenNavigationTabs(
      ["usage", "pullRequests"],
      "threads",
      "pullRequests",
    );
    expect(visibleNavigationTabs(undefined, hidden)).toEqual(["threads", "issues"]);
    const activeHidden = effectiveHiddenNavigationTabs(["issues"], "issues", "issues");
    expect(visibleNavigationTabs(undefined, activeHidden)).toEqual([
      "threads",
      "pullRequests",
      "usage",
    ]);
    expect(
      visibleNavigationTabs(
        undefined,
        effectiveHiddenNavigationTabs(["issues", "pullRequests"], "threads", "issues"),
      ),
    ).toEqual(["threads", "usage"]);
    expect(
      visibleNavigationTabs(undefined, effectiveHiddenNavigationTabs([], "threads", "issues")),
    ).toEqual(["threads", "issues", "usage"]);
  });

  it("drops removed coordinate preferences and falls back to threads", () => {
    expect(
      resolveNavigationTabOrder(["coordinate", "usage", "threads", "pullRequests", "issues"]),
    ).toEqual(["usage", "threads", "pullRequests", "issues"]);
    expect(resolveHiddenNavigationTabs(["coordinate", "usage"])).toEqual(["usage"]);
    expect(
      resolveSelectedNavigationTab(
        ["coordinate", "threads", "pullRequests", "issues", "usage"],
        [],
        "coordinate" as unknown as NavigationTab,
      ),
    ).toBe("threads");
    const restored = initialWorkspaceTabsState("coordinate" as unknown as NavigationTab);
    expect(restored.selectedTab).toBe("threads");
    expect(
      workspaceTabsReducer(restored, {
        type: "select",
        tab: "coordinate" as unknown as NavigationTab,
      }).selectedTab,
    ).toBe("threads");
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
