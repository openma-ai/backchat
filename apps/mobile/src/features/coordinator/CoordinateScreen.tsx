import { EnvironmentId, ThreadId } from "@t3tools/contracts";
import { msg, useGT, useMessages, type Msg } from "gt-react-native";
import { useEffect, useState } from "react";
import { Pressable, ScrollView, TextInput, View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import { EmptyState } from "../../components/ui/EmptyState";
import { ScreenScrollView } from "../../components/ui/ScreenScrollView";
import { SegmentedControl } from "../../components/ui/SegmentedControl";
import { SymbolView } from "../../components/ui/AppSymbol";
import { cn } from "../../lib/cn";
import { useProjects } from "../../state/entities";
import { useSavedRemoteConnections } from "../../state/use-remote-environment-registry";
import { useSelectWorkspaceDetail } from "../layout/workspace/useSelectWorkspaceDetail";
import {
  addMobileCoordinatorBlockEdge,
  createMobileCoordinatorIssue,
  ensureMobileCoordinatorThread,
  fetchMobileCoordinatorPulse,
  stewardAvatarBadge,
  updateMobileCoordinatorConfig,
  type CoordinatorBackendKind,
  type CoordinatorMobilePulse,
} from "./coordinatorMobileApi";
import { recordMobileCoordinatorThread } from "./coordinatorThreadRegistry";

type CoordinateSegment = "needs-you" | "frontier" | "workers";

const SEGMENTS = [
  { value: "needs-you", label: msg({ context: "coordinator tab segment" })`Needs you` },
  { value: "frontier", label: msg({ context: "coordinator tab segment" })`Frontier` },
  { value: "workers", label: msg({ context: "coordinator tab segment" })`Workers` },
] as const satisfies ReadonlyArray<{
  readonly value: CoordinateSegment;
  readonly label: string | Msg;
}>;

function backendLabelText(backend: CoordinatorBackendKind, gt: ReturnType<typeof useGT>): string {
  switch (backend) {
    case "github":
      return gt`GitHub (gh)`;
    case "gitlab":
      return gt`GitLab (glab)`;
    case "linear":
      return gt`Linear`;
    case "local":
      return gt`Local DAG`;
  }
}

export function CoordinateScreen() {
  const gt = useGT();
  const m = useMessages();
  const projects = useProjects().filter((project) => project.archivedAt == null);
  const { savedConnectionsById } = useSavedRemoteConnections();
  const selectDetail = useSelectWorkspaceDetail();

  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [segment, setSegment] = useState<CoordinateSegment>("needs-you");
  const [pulse, setPulse] = useState<CoordinatorMobilePulse | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [newTitle, setNewTitle] = useState("");
  const [newLabels, setNewLabels] = useState("");
  const [blockFrom, setBlockFrom] = useState("");
  const [blockTo, setBlockTo] = useState("");
  const [submitting, setSubmitting] = useState(false);

  const activeProject =
    projects.find((project) => `${project.environmentId}:${project.id}` === selectedKey) ??
    projects[0] ??
    null;
  const activeConnection = activeProject
    ? (savedConnectionsById[activeProject.environmentId] ?? null)
    : null;

  const reload = async () => {
    if (!activeProject || !activeConnection) return;
    setLoading(true);
    setError(null);
    try {
      const data = await fetchMobileCoordinatorPulse(activeConnection, activeProject.id);
      recordMobileCoordinatorThread(
        activeProject.environmentId,
        activeProject.id,
        data.config.coordinatorThreadId,
      );
      setPulse(data);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
    setLoading(false);
  };

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- loads live Coordinator pulse from the selected environment server
  useEffect(() => {
    if (!activeProject || !activeConnection) return;
    let cancelled = false;
    void fetchMobileCoordinatorPulse(activeConnection, activeProject.id)
      .then((data) => {
        recordMobileCoordinatorThread(
          activeProject.environmentId,
          activeProject.id,
          data.config.coordinatorThreadId,
        );
        if (!cancelled) {
          setPulse(data);
          setError(null);
        }
      })
      .catch((err) => {
        if (!cancelled) {
          setError(err instanceof Error ? err.message : String(err));
        }
      });
    return () => {
      cancelled = true;
    };
  }, [activeProject, activeConnection]);

  if (projects.length === 0 || activeProject === null) {
    return (
      <ScreenScrollView contentContainerClassName="flex-1 justify-center px-5 py-10">
        <EmptyState
          title={gt`No project stewards yet`}
          detail={gt`Connect a machine with a project to coordinate Milestones, Issue DAGs, and Mabox workers from your phone.`}
        />
      </ScreenScrollView>
    );
  }

  const activeAvatar = stewardAvatarBadge(activeProject.title);
  const needsYouCount =
    (pulse?.needsYou.length ?? 0) +
    (pulse?.conflicts.length ?? 0) +
    (pulse?.unreadEvents.length ?? 0);

  const openThread = (threadId: string) => {
    selectDetail({
      name: "Thread",
      params: {
        environmentId: EnvironmentId.make(activeProject.environmentId),
        threadId: ThreadId.make(threadId),
      },
    });
  };

  const handleOpenSteward = async () => {
    if (!activeConnection) return;
    setSubmitting(true);
    setError(null);
    try {
      const ensured = await ensureMobileCoordinatorThread(activeConnection, {
        projectId: activeProject.id,
      });
      recordMobileCoordinatorThread(
        activeProject.environmentId,
        activeProject.id,
        ensured.threadId,
      );
      openThread(ensured.threadId);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
    setSubmitting(false);
  };

  const handleCreateIssue = async () => {
    const title = newTitle.trim();
    if (!title || !activeConnection) return;
    const isolation = pulse?.dispatchPlan.maboxAvailable ? "mabox" : "worktree";
    const labels = newLabels
      .split(",")
      .map((label) => label.trim())
      .filter((label) => label.length > 0);
    setSubmitting(true);
    setError(null);
    try {
      await createMobileCoordinatorIssue(activeConnection, {
        projectId: activeProject.id,
        title,
        labels,
        isolation,
      });
      setNewTitle("");
      setNewLabels("");
      await reload();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
    setSubmitting(false);
  };

  const handleAddBlock = async () => {
    const fromKey = blockFrom.trim();
    const toKey = blockTo.trim();
    if (!fromKey || !toKey || !activeConnection) return;
    setSubmitting(true);
    setError(null);
    try {
      await addMobileCoordinatorBlockEdge(activeConnection, {
        projectId: activeProject.id,
        fromKey,
        toKey,
      });
      setBlockFrom("");
      setBlockTo("");
      await reload();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
    setSubmitting(false);
  };

  const handleToggleMabox = async () => {
    if (!pulse || !activeConnection) return;
    setSubmitting(true);
    try {
      await updateMobileCoordinatorConfig(activeConnection, {
        projectId: activeProject.id,
        maboxPreferred: !pulse.config.maboxPreferred,
      });
      await reload();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
    setSubmitting(false);
  };

  return (
    <ScreenScrollView contentContainerClassName="gap-4 px-4 pb-10 pt-3">
      {projects.length > 1 ? (
        <ScrollView
          horizontal
          showsHorizontalScrollIndicator={false}
          contentContainerClassName="gap-2 py-1"
        >
          {projects.map((project) => {
            const key = `${project.environmentId}:${project.id}`;
            const isSelected =
              project.id === activeProject.id &&
              project.environmentId === activeProject.environmentId;
            const avatar = stewardAvatarBadge(project.title);
            return (
              <Pressable
                key={key}
                accessibilityRole="button"
                onPress={() => setSelectedKey(key)}
                className={cn(
                  "flex-row items-center gap-2 rounded-full border px-3 py-1.5",
                  isSelected
                    ? "border-primary bg-primary/10"
                    : "border-border-subtle bg-surface-elevated",
                )}
              >
                <View
                  className={cn(
                    "size-6 items-center justify-center rounded-full",
                    avatar.surfaceClass,
                  )}
                >
                  <Text className={cn("font-t3-bold text-3xs", avatar.textClass)}>
                    {avatar.letters}
                  </Text>
                </View>
                <Text
                  className={cn(
                    "font-t3-medium text-xs",
                    isSelected ? "text-foreground" : "text-foreground-muted",
                  )}
                  numberOfLines={1}
                >
                  {project.title}
                </Text>
              </Pressable>
            );
          })}
        </ScrollView>
      ) : null}

      <View className="rounded-2xl border border-border-subtle bg-surface-elevated p-4">
        <View className="flex-row items-center justify-between gap-3">
          <View className="min-w-0 flex-1 flex-row items-center gap-3">
            <View
              className={cn(
                "size-11 items-center justify-center rounded-2xl",
                activeAvatar.surfaceClass,
              )}
            >
              <Text className={cn("font-t3-bold text-sm", activeAvatar.textClass)}>
                {activeAvatar.letters}
              </Text>
            </View>
            <View className="min-w-0 flex-1">
              <Text className="font-t3-semibold text-base text-foreground" numberOfLines={1}>
                {gt`${{ project: activeProject.title }} Steward`}
              </Text>
              <Text className="text-xs text-foreground-muted" numberOfLines={1}>
                {pulse
                  ? `${backendLabelText(pulse.backend, gt)}${pulse.remoteSlug ? ` · ${pulse.remoteSlug}` : ""}`
                  : gt`Pure Steward · Read-only repo · Scratchpad`}
              </Text>
            </View>
          </View>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={gt`Refresh coordinator pulse`}
            onPress={() => void reload()}
            disabled={loading}
            className="size-9 items-center justify-center rounded-full bg-subtle active:opacity-70"
          >
            <SymbolView name="arrow.clockwise" size={16} />
          </Pressable>
        </View>

        <View className="mt-3 flex-row gap-2">
          <Pressable
            accessibilityRole="button"
            disabled={submitting || !activeConnection}
            onPress={() => void handleOpenSteward()}
            className="flex-1 flex-row items-center justify-center gap-2 rounded-xl bg-primary px-3 py-2.5 active:opacity-85"
          >
            <SymbolView name="robot" size={16} />
            <Text className="font-t3-semibold text-xs text-primary-foreground">
              {gt`Chat with Steward`}
            </Text>
          </Pressable>
          {pulse?.dispatchPlan.maboxAvailable ? (
            <Pressable
              accessibilityRole="button"
              disabled={submitting}
              onPress={() => void handleToggleMabox()}
              className="flex-row items-center justify-center rounded-xl border border-success/40 bg-success/10 px-3 py-2.5 active:opacity-80"
            >
              <Text className="font-t3-medium text-xs text-success-foreground">
                {pulse.config.maboxPreferred ? gt`Mabox: ON` : gt`Mabox: OFF`}
              </Text>
            </Pressable>
          ) : null}
        </View>
      </View>

      {error ? (
        <View className="rounded-xl border border-danger/40 bg-danger/10 px-3.5 py-2.5">
          <Text className="text-xs text-danger-foreground">{error}</Text>
        </View>
      ) : null}

      {pulse?.dispatchPlan.recommendMabox ? (
        <View className="rounded-2xl border border-warning/40 bg-warning/10 p-3.5">
          <Text className="font-t3-semibold text-xs text-warning-foreground">
            {gt`Unlock Parallel Throughput with Mabox MicroVMs`}
          </Text>
          <Text className="mt-1 text-xs text-foreground-muted">
            {pulse.dispatchPlan.maboxRecommendationReason}
          </Text>
        </View>
      ) : null}

      {pulse ? (
        <View className="flex-row gap-2">
          <View className="flex-1 items-center rounded-xl border border-border-subtle bg-surface-elevated py-2">
            <Text className="font-t3-bold text-base text-success-foreground">
              {pulse.plan.counts.ready}
            </Text>
            <Text className="text-3xs text-foreground-muted">{gt`Ready`}</Text>
          </View>
          <View className="flex-1 items-center rounded-xl border border-border-subtle bg-surface-elevated py-2">
            <Text className="font-t3-bold text-base text-primary">{pulse.plan.counts.running}</Text>
            <Text className="text-3xs text-foreground-muted">{gt`Running`}</Text>
          </View>
          <View className="flex-1 items-center rounded-xl border border-border-subtle bg-surface-elevated py-2">
            <Text className="font-t3-bold text-base text-warning-foreground">
              {pulse.plan.counts.blocked}
            </Text>
            <Text className="text-3xs text-foreground-muted">{gt`Blocked`}</Text>
          </View>
          <View className="flex-1 items-center rounded-xl border border-border-subtle bg-surface-elevated py-2">
            <Text className="font-t3-bold text-base text-danger-foreground">
              {pulse.plan.counts.failed + pulse.plan.counts.blockedByFailure}
            </Text>
            <Text className="text-3xs text-foreground-muted">{gt`Failed`}</Text>
          </View>
          <View className="flex-1 items-center rounded-xl border border-border-subtle bg-surface-elevated py-2">
            <Text className="font-t3-bold text-base text-foreground">{pulse.plan.counts.done}</Text>
            <Text className="text-3xs text-foreground-muted">{gt`Done`}</Text>
          </View>
        </View>
      ) : null}

      {pulse && pulse.plan.criticalPath.length > 0 ? (
        <View className="flex-row flex-wrap items-center gap-1.5 rounded-xl border border-border-subtle bg-surface-elevated px-3 py-2">
          <Text className="font-t3-medium text-xs text-foreground-muted">{gt`Critical Path:`}</Text>
          <Text className="font-t3-mono text-xs text-foreground">
            {pulse.plan.criticalPath.join(" → ")}
          </Text>
        </View>
      ) : null}

      <SegmentedControl
        selected={segment}
        onSelect={setSegment}
        options={SEGMENTS.map((item) => ({
          value: item.value,
          label:
            item.value === "needs-you" && needsYouCount > 0
              ? `${m(item.label)} (${needsYouCount})`
              : m(item.label),
        }))}
      />

      {segment === "needs-you" ? (
        <View className="gap-2.5">
          {pulse && pulse.conflicts.length > 0 ? (
            <View className="rounded-2xl border border-danger/40 bg-danger/10 p-3.5">
              <Text className="font-t3-semibold text-xs text-danger-foreground">
                {gt`Cross-Worktree File Conflicts`}
              </Text>
              {pulse.conflicts.map((conflict) => (
                <Text key={conflict.filePath} className="mt-1 font-t3-mono text-xs text-foreground">
                  {conflict.filePath} ({conflict.threadIds.join(", ")})
                </Text>
              ))}
            </View>
          ) : null}

          {pulse && pulse.needsYou.length > 0 ? (
            pulse.needsYou.map((worker) => (
              <Pressable
                key={worker.threadId}
                accessibilityRole="button"
                onPress={() => openThread(worker.threadId)}
                className="rounded-2xl border border-warning/40 bg-surface-elevated p-3.5 active:bg-subtle"
              >
                <View className="flex-row items-center justify-between gap-2">
                  <Text
                    className="min-w-0 flex-1 font-t3-semibold text-sm text-foreground"
                    numberOfLines={1}
                  >
                    {worker.title}
                  </Text>
                  <Text className="font-t3-medium text-xs text-warning-foreground">
                    {worker.status}
                  </Text>
                </View>
                {worker.pendingPrompt ? (
                  <Text className="mt-1 text-xs text-foreground-muted" numberOfLines={2}>
                    {worker.pendingPrompt}
                  </Text>
                ) : null}
              </Pressable>
            ))
          ) : pulse && pulse.conflicts.length === 0 ? (
            <View className="rounded-2xl border border-border-subtle bg-surface-elevated px-4 py-6 items-center">
              <Text className="font-t3-medium text-sm text-foreground">
                {gt`All clear, silent mode`}
              </Text>
              <Text className="mt-1 text-center text-xs text-foreground-muted">
                {gt`Zero tokens spent while no workers need approval or hit conflicts.`}
              </Text>
            </View>
          ) : null}
        </View>
      ) : null}

      {segment === "frontier" ? (
        <View className="gap-3">
          {pulse && pulse.dispatchPlan.items.length > 0 ? (
            pulse.dispatchPlan.items.map((item) => (
              <View
                key={item.issue.node.key}
                className="rounded-2xl border border-border-subtle bg-surface-elevated p-3.5"
              >
                <View className="flex-row items-center gap-2">
                  <Text className="font-t3-mono text-xs font-semibold text-foreground">
                    {item.issue.node.key}
                  </Text>
                  <Text
                    className="min-w-0 flex-1 font-t3-medium text-sm text-foreground"
                    numberOfLines={2}
                  >
                    {item.issue.node.title}
                  </Text>
                  {item.issue.onCriticalPath ? (
                    <View className="rounded-full bg-primary/15 px-2 py-0.5">
                      <Text className="font-t3-semibold text-3xs text-primary">{gt`Critical`}</Text>
                    </View>
                  ) : null}
                </View>
                <View className="mt-2 flex-row flex-wrap items-center gap-1.5">
                  <View className="rounded-md bg-subtle px-2 py-0.5">
                    <Text className="text-3xs text-foreground-muted">
                      {item.route.target.providerInstanceId}
                      {item.route.target.model ? ` · ${item.route.target.model}` : ""}
                    </Text>
                  </View>
                  <View className="rounded-md bg-subtle px-2 py-0.5">
                    <Text className="text-3xs text-foreground-muted">
                      {item.isolation === "mabox" ? gt`Mabox L3` : gt`Worktree`}
                    </Text>
                  </View>
                  {item.branchFromDep ? (
                    <Text className="text-3xs text-foreground-muted">
                      {gt`from ${{ dep: item.branchFromDep }}`}
                    </Text>
                  ) : null}
                </View>
                {item.route.status === "unavailable" ? (
                  <Text className="mt-1.5 text-xs text-danger-foreground">{item.route.reason}</Text>
                ) : null}
              </View>
            ))
          ) : (
            <View className="rounded-2xl border border-border-subtle bg-surface-elevated px-4 py-5 items-center">
              <Text className="text-center text-xs text-foreground-muted">
                {gt`No ready issues on the frontier yet. Add an issue node below.`}
              </Text>
            </View>
          )}

          <View className="gap-2.5 rounded-2xl border border-border-subtle bg-surface-elevated p-3.5">
            <Text className="font-t3-semibold text-xs text-foreground">{gt`Quick DAG Actions`}</Text>
            <TextInput
              value={newTitle}
              onChangeText={setNewTitle}
              placeholder={gt`New issue title`}
              className="rounded-xl border border-border-subtle bg-screen px-3 py-2 text-xs text-foreground"
            />
            <View className="flex-row gap-2">
              <TextInput
                value={newLabels}
                onChangeText={setNewLabels}
                placeholder={gt`Labels (e.g. spec, rust)`}
                className="flex-1 rounded-xl border border-border-subtle bg-screen px-3 py-2 text-xs text-foreground"
              />
              <Pressable
                accessibilityRole="button"
                disabled={submitting || !newTitle.trim()}
                onPress={() => void handleCreateIssue()}
                className="items-center justify-center rounded-xl bg-primary px-4 py-2 active:opacity-80"
              >
                <Text className="font-t3-semibold text-xs text-primary-foreground">{gt`Add`}</Text>
              </Pressable>
            </View>
            <View className="flex-row items-center gap-2 pt-1">
              <TextInput
                value={blockFrom}
                onChangeText={setBlockFrom}
                placeholder={gt`Upstream (#1)`}
                className="flex-1 rounded-xl border border-border-subtle bg-screen px-3 py-2 text-xs text-foreground"
              />
              <Text className="text-xs text-foreground-muted">→</Text>
              <TextInput
                value={blockTo}
                onChangeText={setBlockTo}
                placeholder={gt`Blocked (#2)`}
                className="flex-1 rounded-xl border border-border-subtle bg-screen px-3 py-2 text-xs text-foreground"
              />
              <Pressable
                accessibilityRole="button"
                disabled={submitting || !blockFrom.trim() || !blockTo.trim()}
                onPress={() => void handleAddBlock()}
                className="items-center justify-center rounded-xl bg-subtle-strong px-3 py-2 active:opacity-80"
              >
                <Text className="font-t3-semibold text-xs text-foreground">{gt`Block`}</Text>
              </Pressable>
            </View>
          </View>
        </View>
      ) : null}

      {segment === "workers" ? (
        <View className="gap-2.5">
          {pulse && pulse.activeWorkers.length > 0 ? (
            pulse.activeWorkers.map((worker) => (
              <Pressable
                key={worker.threadId}
                accessibilityRole="button"
                onPress={() => openThread(worker.threadId)}
                className="rounded-2xl border border-border-subtle bg-surface-elevated p-3.5 active:bg-subtle"
              >
                <View className="flex-row items-center justify-between gap-2">
                  <Text
                    className="min-w-0 flex-1 font-t3-medium text-sm text-foreground"
                    numberOfLines={1}
                  >
                    {worker.title}
                  </Text>
                  <Text className="font-t3-medium text-xs text-primary">{worker.status}</Text>
                </View>
                <Text className="mt-1 text-xs text-foreground-muted" numberOfLines={1}>
                  {[
                    worker.issueKey,
                    worker.providerInstanceId,
                    worker.model,
                    worker.dirtyFiles && worker.dirtyFiles.length > 0
                      ? `${worker.dirtyFiles.length} dirty`
                      : null,
                  ]
                    .filter(Boolean)
                    .join(" · ")}
                </Text>
              </Pressable>
            ))
          ) : (
            <View className="rounded-2xl border border-border-subtle bg-surface-elevated px-4 py-6 items-center">
              <Text className="text-xs text-foreground-muted">
                {gt`No active workers running for this project.`}
              </Text>
            </View>
          )}
        </View>
      ) : null}
    </ScreenScrollView>
  );
}
