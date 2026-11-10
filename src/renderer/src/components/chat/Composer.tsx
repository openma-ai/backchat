import { configValuesFromOptions } from "@/lib/recent-run-preferences";
import { ComposerSurface, ComposerInput, ComposerAction } from "./ComposerPrimitives";
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type Ref } from "react";
import { CornerDownLeftIcon, PlusIcon, SquareIcon } from "@/components/Icons";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { createComposerDraftStore } from "@openma/common/chat-ui";
import { toast } from "sonner";
import type {
  PromptAnnotation,
  PromptAttachment,
  PromptSessionReference,
} from "@shared/session-events.js";
import type { ElicitationResponseInfo } from "@shared/api.js";
import type { AgentMessageIntent } from "@shared/agent-interaction.js";
import type { AcpSessionConfigOption } from "@/lib/session-config-options";
import type { SessionGoal, SessionRow } from "@/lib/session-types";
import {
  selectSessions,
  sessionStore,
  useSessionStore,
  type AcpAvailableCommand,
  type BrokerAsk,
} from "@/lib/session-store";
import { useI18n } from "@/lib/i18n";
import { AGENTS_QUERY_KEY } from "@/lib/agent-query";
import { removeSuggestionTemplateSlot, type ComposerSuggestionDraft } from "@/lib/home-suggestion-flow";
import { AgentIcon } from "@/components/AgentIcon";
import { ShimmerText } from "@/components/ui/ShimmerText";
import { cn } from "@/lib/utils";
import { describeRunningMessageAction } from "@/lib/composer-delivery";
import { buildComposerSubmitText, canSubmitComposer, resolveComposerKeyAction } from "@/lib/composer-prompt";
import {
  HOST_PLAN_COMMAND,
  hostSessionStateAction,
  isBareHostForkText,
  isHostForkSlashCommand,
  isSkillSlashCommand,
  pendingArgumentCommand,
  slashCommandConfigAction,
  withHostForkCommand,
} from "@/lib/composer-slash-commands";
import {
  applySlashInputHint,
  resolveSlashInputHint,
} from "@/lib/composer-slash-input-hint";
import { promptAnnotationStore } from "@/lib/prompt-annotations";
import { useComposerContextState } from "@/lib/composer-context-state";
import { composerPasteRouter } from "@/lib/composer-paste-router";
import { collectTransferFiles, shouldConsumePaste } from "@/lib/composer-transfer";
import { ComposerAnnotationStrip } from "./ComposerAnnotations";
import { ComposerAuthControls, ComposerSessionStateSlot, InlineComposerOptionControls, PermissionModeChip, SessionRunChip } from "./ComposerSessionControls";
import {
  armedCommandSessionStatePresentation,
  armedCommandStillPending,
  goalSessionStatePresentation,
  selectComposerSessionStatePresentation,
} from "@/lib/composer-session-state";
import {
  planModeExitAction,
  planModeSessionStatePresentation,
} from "@/lib/plan-mode-session-state";
import {
  AttachmentPreviewStrip,
  MentionedFileStrip,
  SessionReferenceStrip,
  SkillCommandChip,
  SuggestionTemplateEditor,
} from "./ComposerContentParts";
import { ComposerSlashCommandMenu } from "./ComposerSlashCommandMenu";
import { useComposerSuggestionState } from "@/lib/composer-suggestion-state";
import {
  useComposerHarnessLiveAuth,
  composerHarnessLiveAuthKey,
  syncLiveSessionHarnessCache,
} from "@/lib/composer-harness-live-auth";
import {
  useComposerHarnessState,
  composerActionDisabled,
  composerAuthNeeded,
  composerHarnessAuthChecking,
} from "@/lib/composer-harness-state";
import { reconnectAuthenticatedSession } from "@/lib/session-auth-recovery";
import { useComposerSlashState } from "@/lib/composer-slash-state";
import {
  filterSessionMentionCandidates,
  filterFileMentionCandidates,
  consumeSessionMention,
  createBrowseFileMentionCandidate,
  resolveSessionMention,
  type ComposerMentionCandidate,
  type FileMentionCandidate,
  type SessionMentionCandidate,
} from "@/lib/composer-mentions";
import { ComposerSessionMentionMenu } from "./ComposerSessionMentionMenu";
import { ComposerBrokerAsk } from "./ComposerAskPanel";
import { subscribeComposerRestore } from "../../lib/composer-restore";

function composerDraftStorage(): Storage | undefined {
  try {
    return typeof window === "undefined" ? undefined : window.localStorage;
  } catch {
    return undefined;
  }
}

const composerTextBySession = createComposerDraftStore({
  namespace: "backchat.composer",
  storage: composerDraftStorage(),
});

/** Armed commands outlive their Composer instance. Submitting from a draft
 *  navigates to the new session, which remounts this component — component
 *  state would drop the chip exactly when the round trip needs it held. The
 *  draft entry is handed to whichever session mounts next. */
const armedCommandBySession = new Map<string, AcpAvailableCommand>();
const DRAFT_ARMED_HANDOFF = "draft:armed-handoff";

export function Composer({
  motionRef,
  sessionId,
  sessionAgentId,
  agentPickerLabel: providedAgentPickerLabel,
  agentPickerAgentIds,
  disabled,
  running,
  placeholder,
  inputLabel,
  availableCommands,
  attachmentDefaultPath,
  lockedAgentId,
  pickedAgentId,
  sessionAuthRequired = false,
  sessionAuthRetryAllowed = false,
  sessionAuth,
  sessionSupportsLogout = false,
  suggestionDraft,
  goal,
  pendingAsk,
  currentModeId,
  promptQueueEnabled = true,
  compactChips = false,
  onUserInput = () => undefined,
  configOptions,
  onPickAgent,
  onSetConfigOption,
  onResolveAsk,
  canFork = false,
  onFork,
  onRequestAuth,
  onSubmit,
  onCancel,
}: {
  /** Measure/animate the existing card without adding a layout wrapper. */
  motionRef?: Ref<HTMLDivElement>;
  sessionId?: string;
  sessionAgentId?: string;
  agentPickerLabel?: string;
  agentPickerAgentIds?: string[];
  disabled: boolean;
  running: boolean | undefined;
  placeholder: string;
  /** Accessible name when this composer is bound to a project coordinator. */
  inputLabel?: string;
  availableCommands?: AcpAvailableCommand[];
  attachmentDefaultPath?: string;
  lockedAgentId: string | null;
  pickedAgentId: string | null;
  sessionAuthRequired?: boolean;
  sessionAuthRetryAllowed?: boolean;
  sessionAuth?: SessionRow["auth"];
  sessionSupportsLogout?: boolean;
  suggestionDraft?: ComposerSuggestionDraft | null;
  goal?: SessionGoal;
  pendingAsk?: BrokerAsk;
  currentModeId?: string;
  promptQueueEnabled?: boolean;
  /** Side/narrow composers drop chip text labels (icon + chevron only) so
   *  Workspace write / Standard / High do not truncate to "Stan". */
  compactChips?: boolean;
  onUserInput?: (hasContent: boolean) => void;
  configOptions?: AcpSessionConfigOption[];
  onPickAgent: (agentId: string) => void;
  onSetConfigOption?: (configId: string, value: string | boolean) => void | Promise<void>;
  onResolveAsk?: (
    optionId: string | null,
    approve?: boolean,
    elicitation?: ElicitationResponseInfo,
  ) => void | Promise<void>;
  canFork?: boolean;
  onFork?: () => void;
  onRequestAuth?: () => void;
  onSubmit: (
    text: string,
    attachments?: PromptAttachment[],
    intent?: AgentMessageIntent,
    configOverrides?: Record<string, string | boolean>,
    selectedAgentId?: string,
    annotations?: PromptAnnotation[],
    sessionReferences?: PromptSessionReference[],
  ) => void;
  onCancel: () => void;
}) {
  const { t } = useI18n();
  const composerTextKey = sessionId ?? "draft:pending";
  const [text, setTextState] = useState(
    () => composerTextBySession.read(composerTextKey),
  );
  const setText: typeof setTextState = (next) => {
    setTextState((current) => {
      const resolved = typeof next === "function" ? next(current) : next;
      composerTextBySession.write(composerTextKey, resolved);
      return resolved;
    });
  };
  useEffect(() => {
    if (!sessionId) return;
    return subscribeComposerRestore(sessionId, (restored) => {
      setText((current) => (current.trim() ? current : restored));
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sessionId]);

  useEffect(() => {
    setTextState(composerTextBySession.read(composerTextKey));
  }, [composerTextKey]);
  const [caret, setCaret] = useState(0);
  const [dismissedMentionText, setDismissedMentionText] = useState<string | null>(null);
  /** The text whose slash-hint ghost the user dismissed with Escape. */
  const [dismissedHintText, setDismissedHintText] = useState<string | null>(null);
  const [mentionPickerIndex, setMentionPickerIndex] = useState(0);
  const [fileMentionCandidates, setFileMentionCandidates] = useState<FileMentionCandidate[]>([]);
  const [mentionedFileAttachmentIds, setMentionedFileAttachmentIds] = useState<Set<string>>(
    () => new Set(),
  );
  const [sessionReferences, setSessionReferences] = useState<PromptSessionReference[]>([]);
  const taRef = useRef<HTMLTextAreaElement>(null);
  // Inline skill token: the chip overlays the first text line and the
  // textarea indents its first line by the measured chip width.
  const skillChipRef = useRef<HTMLSpanElement>(null);
  const [skillIndent, setSkillIndent] = useState(0);
  const persistedSessions = useSessionStore(selectSessions);
  const composerSessionSelector = useMemo(() => (store: typeof sessionStore) => sessionId ? store.get(sessionId) : store.active(), [sessionId]);
  const composerSession = useSessionStore(composerSessionSelector);
  const remoteTarget = composerSession?.executionTarget;
  const isRemote = !!remoteTarget;
  const agentPickerLabel = remoteTarget?.agentName ?? providedAgentPickerLabel;
  const supportsSteering = sessionId
    ? persistedSessions.find((session) => session.id === sessionId)?.supportsSteering
    : false;
  const mentionCandidates = useMemo<SessionMentionCandidate[]>(
    () => persistedSessions.map((session) => ({
      id: session.id,
      label: session.label || session.id,
      agentId: session.agent_id,
    })),
    [persistedSessions],
  );
  const mentionMatch = useMemo(
    () => resolveSessionMention(text, caret),
    [caret, text],
  );
  useEffect(() => {
    if (isRemote || !mentionMatch || dismissedMentionText === text || !attachmentDefaultPath) {
      setFileMentionCandidates([]);
      return;
    }
    let cancelled = false;
    void window.backchat.uiFsSearchFiles({
      path: attachmentDefaultPath,
      query: mentionMatch.query,
      limit: 8,
    }).then((files) => {
      if (cancelled) return;
      setFileMentionCandidates(files.map((attachment) => ({
        kind: "file" as const,
        id: attachment.id,
        label: attachment.name,
        path: attachment.path,
        attachment,
      })));
    }).catch(() => {
      if (!cancelled) setFileMentionCandidates([]);
    });
    return () => {
      cancelled = true;
    };
  }, [isRemote, attachmentDefaultPath, dismissedMentionText, mentionMatch?.end, mentionMatch?.query, mentionMatch?.start, text]);
  const visibleMentionCandidates = useMemo(
    (): ComposerMentionCandidate[] => !isRemote && mentionMatch && dismissedMentionText !== text
      ? [
          ...[
            ...filterSessionMentionCandidates(
              mentionCandidates,
              sessionId,
              mentionMatch.query,
            ).map((candidate) => ({ ...candidate, kind: "session" as const })),
            ...filterFileMentionCandidates(fileMentionCandidates, mentionMatch.query),
          ].slice(0, 7),
          createBrowseFileMentionCandidate(),
        ]
      : [],
    [isRemote, dismissedMentionText, fileMentionCandidates, mentionCandidates, mentionMatch, sessionId, text],
  );
  const showMentionPicker = visibleMentionCandidates.length > 0;
  const {
    annotations,
    attachments,
    addAttachments,
    attachTransferFiles,
    browserScreenshotNames,
    clearAttachments,
    pickAttachments,
    removeAnnotation,
    removeAttachment,
    removeLastAnnotation,
    removeLastAttachment,
  } = useComposerContextState({
    sessionId,
    disabled: disabled || isRemote,
    attachmentDefaultPath,
    textareaRef: taRef,
  });
  const navigate = useNavigate();
  const {
    enabledAgents,
    agentLocked,
    currentAgentId: localAgentId,
    currentAgent,
    currentEnabledAgent,
    hasHarnessSetup: localHarnessSetup,
    draftConfigValues,
    effectiveAvailableCommands: localCommands,
    effectiveConfigOptions: localConfigOptions,
    primaryIntent: localIntent,
    primaryRunningAction: localRunningAction,
    rememberCurrentRun,
    resetCurrentRunToDefaults,
    resetDraftConfigValues,
    setDraftConfigValues,
  } = useComposerHarnessState({
    sessionAgentId,
    lockedAgentId,
    pickedAgentId,
    agentPickerLabel,
    configOptions,
    availableCommands,
    running,
    supportsSteering,
    promptQueueEnabled,
  });
  const currentAgentId = remoteTarget?.agentId ?? localAgentId;


  const hasHarnessSetup = isRemote || localHarnessSetup;
  const effectiveAvailableCommands = isRemote ? [] : localCommands;
  const effectiveConfigOptions = isRemote ? [] : localConfigOptions;
  const primaryIntent = isRemote ? "submit" : localIntent;
  const primaryRunningAction = isRemote ? (running ? describeRunningMessageAction({ agentId: "openma-remote", intent: "submit" }) : null) : localRunningAction;
  const queryClient = useQueryClient();
  const { liveAuth, liveProbePending, slowAuthProbe } = useComposerHarnessLiveAuth(
    currentAgentId,
    !isRemote && !!currentAgentId,
  );
  useEffect(() => {
    if (isRemote || !sessionAgentId) return;
    syncLiveSessionHarnessCache(queryClient, {
      agentId: sessionAgentId,
      configOptions,
      availableCommands,
      sessionAuth,
      sessionAuthRequired,
    });
  }, [
    availableCommands,
    configOptions,
    isRemote,
    queryClient,
    sessionAgentId,
    sessionAuth,
    sessionAuthRequired,
  ]);
  const sessionAuthState = {
    authRequired: sessionAuthRequired,
    authRetryAllowed: sessionAuthRetryAllowed,
    auth: sessionAuth,
  };
  const authChecking = !isRemote && composerHarnessAuthChecking(liveProbePending, sessionAuthState);
  const probedHarness = currentEnabledAgent?.label ?? currentAgent?.label ?? currentAgentId;
  const harnessProbeText = authChecking && currentAgentId
    ? t(slowAuthProbe ? "chat.harnessProbeSlow" : "chat.harnessProbeChecking", { harness: probedHarness })
    : null;
  const authNeeded = !isRemote && composerAuthNeeded(liveAuth, sessionAuthState, {
    liveProbePending,
  });
  const actionDisabled = composerActionDisabled({
    runningActionDisabled: primaryRunningAction?.disabled,
    hasHarnessSetup,
    authNeeded,
    authChecking,
  });
  const refreshAuth = useMutation({
    mutationFn: async () => {
      await window.backchat.agentsList({ refresh: true });
      return window.backchat.agentsList({ liveProbeAgentId: currentAgentId });
    },
    onSuccess: async (next) => {
      queryClient.setQueryData(AGENTS_QUERY_KEY, next);
      queryClient.setQueryData(
        composerHarnessLiveAuthKey(currentAgentId),
        next.find((item) => item.id === currentAgentId)?.auth ?? null,
      );
      const updated = next.find((item) => item.id === currentAgentId);
      if (updated?.auth?.status === "configured" && sessionId) {
        await reconnectAuthenticatedSession(sessionId);
      }
    },
    onError: (error) => toast.error(error instanceof Error ? error.message : String(error)),
  });
  const composerAvailableCommands = useMemo(
    () => withHostForkCommand(
      effectiveAvailableCommands,
      canFork,
      {
        title: t("chat.continueInNewChat"),
        description: t("chat.continueInNewChatHint"),
      },
    ),
    [canFork, effectiveAvailableCommands, t],
  );
  /** A command that declares an argument hint (ACP `AvailableCommand.input.hint`)
   *  already said what it expects next — Codex's `/review` wants "optional
   *  review instructions", Claude's `/adapt` wants a target and a context. The
   *  composer says it too: as muted ghost text after the typed command, and
   *  as real text once Tab completes it. */
  const slashInputHint = useMemo(
    () => resolveSlashInputHint({
      text,
      commands: composerAvailableCommands,
    }),
    [composerAvailableCommands, text],
  );
  /** Escape hides the ghost until the text changes. The hint itself stays
   *  completable: Escape dismisses the picker, and Tab can still finish the
   *  command afterwards. */
  const slashInputGhost = useMemo(
    () => resolveSlashInputHint({
      text,
      commands: composerAvailableCommands,
      dismissed: dismissedHintText === text,
    }),
    [composerAvailableCommands, dismissedHintText, text],
  );
  /** The ghost reads as one run with the typed command: a space between them
   *  unless the user already typed it. */
  const slashInputGhostText = slashInputGhost
    ? `${/\s$/u.test(text) ? "" : " "}${slashInputGhost.hint}`
    : "";
  const [armedCommand, setArmedCommandState] = useState<AcpAvailableCommand | null>(
    () => armedCommandBySession.get(composerTextKey)
      ?? armedCommandBySession.get(DRAFT_ARMED_HANDOFF)
      ?? null,
  );
  const setArmedCommand = (next: AcpAvailableCommand | null) => {
    if (next) armedCommandBySession.set(composerTextKey, next);
    else armedCommandBySession.delete(composerTextKey);
    armedCommandBySession.delete(DRAFT_ARMED_HANDOFF);
    setArmedCommandState(next);
  };
  const armedSentRef = useRef(false);
  const armedObservedRunRef = useRef(false);
  const disarm = () => {
    armedSentRef.current = false;
    armedObservedRunRef.current = false;
    setArmedCommand(null);
  };
  // Hold the chip across the round trip. The state it is entering only arrives
  // with the agent's snapshot, so releasing at submit time left the composer
  // with no state for a beat.
  useEffect(() => {
    if (!armedCommand) return;
    if (
      !armedCommandSessionStatePresentation(armedCommand, {
        goal: t("chat.goalStatus"),
      })
    ) {
      disarm();
      return;
    }
    if (armedSentRef.current && running) armedObservedRunRef.current = true;
    if (
      !armedCommandStillPending({
        sent: armedSentRef.current,
        observedRun: armedObservedRunRef.current,
        stateActive: !!goal,
        running: !!running,
      })
    ) {
      disarm();
    }
  }, [armedCommand, goal, running, t]);
  const composerSessionState = selectComposerSessionStatePresentation([
    {
      // An armed command outranks the states it is about to enter: it is the
      // thing the next Enter will do.
      priority: 5,
      presentation: armedCommand
        ? armedCommandSessionStatePresentation(armedCommand, {
          goal: t("chat.goalStatus"),
        })
        : undefined,
    },
    {
      priority: 10,
      presentation: planModeSessionStatePresentation(
        {
          agentId: currentAgentId,
          currentModeId,
          configOptions: effectiveConfigOptions,
          draftConfigValues,
        },
        {
          label: t("chat.plan"),
          title: t("chat.planActiveHint"),
        },
      ),
    },
    {
      priority: 20,
      presentation: goalSessionStatePresentation(
        goal,
        t("chat.goalStatus"),
      ),
    },
  ]);
  const planExit = planModeExitAction({
    configOptions: effectiveConfigOptions,
    availableCommands: composerAvailableCommands,
    draftConfigValues,
  });
  /** The chip's dismiss control. Each session state cancels through its own
   * transport: plan resets a config option (draft overrides included), goal
   * sends its control command the way ACP invokes commands. Plan reads the
   * live config catalogue rather than a static value, so it stays ahead of
   * the declared exit. */
  const sessionStateExit = (() => {
    if (!composerSessionState) return undefined;
    // Disarming is local: nothing was sent, so nothing has to be undone.
    if (composerSessionState.kind === "armed_command") {
      return disarm;
    }
    const applyConfig = (configId: string, value: string | boolean) => () => {
      if (lockedAgentId) {
        void onSetConfigOption?.(configId, value);
        return;
      }
      setDraftConfigValues((prev) => ({ ...prev, [configId]: value }));
    };
    if (composerSessionState.kind === "plan_mode") {
      return planExit ? applyConfig(planExit.configId, planExit.value) : undefined;
    }
    const exit = composerSessionState.exit;
    if (!exit) return undefined;
    if (exit.kind === "setConfigOption") return applyConfig(exit.configId, exit.value);
    // A control prompt needs a live session to reach.
    if (!sessionId || !hasHarnessSetup) return undefined;
    const sendPrompt = (text: string) => {
      onSubmit(
        text,
        undefined,
        primaryIntent,
        draftConfigValues,
        currentEnabledAgent?.id,
        [],
      );
    };
    if (exit.kind === "extensionMethod") {
      // Prefer the method the agent advertised: it leaves the state without
      // spending a turn. Runtimes without an extension channel reject the
      // call, so fall back to the transport the presentation declared.
      return () => {
        void window.backchat
          .sessionRequestExtension({
            session_id: sessionId,
            method: exit.method,
            ...(exit.params ? { params: exit.params } : {}),
          })
          .catch(() => {
            if (exit.fallback) sendPrompt(exit.fallback.text);
          });
      };
    }
    return () => sendPrompt(exit.text);
  })();
  const {
    clearDismissal,
    clearSelectedSkill,
    dismissPicker,
    movePicker,
    pickerIndex,
    selectedSkillCommand,
    selectSkillCommand,
    setDismissedSlashText,
    setPickerIndex,
    showPicker,
    slashCommandSections,
    visibleSlashCommands,
  } = useComposerSlashState({
    text,
    availableCommands: composerAvailableCommands,
  });
  useLayoutEffect(() => {
    if (!selectedSkillCommand) {
      setSkillIndent(0);
      return;
    }
    const measure = () => {
      const width = skillChipRef.current?.offsetWidth ?? 0;
      setSkillIndent(width > 0 ? width + 8 : 0);
    };
    measure();
    // Fonts and the chip's truncation settle a frame later.
    const frame = requestAnimationFrame(measure);
    return () => cancelAnimationFrame(frame);
  }, [selectedSkillCommand]);
  const {
    suggestionFillActive,
    suggestionTemplate,
    setSuggestionTemplate,
    suggestionSlotValue,
    setSuggestionSlotValue,
    suggestionSlotInputRef,
    cancelSuggestionFill,
  } = useComposerSuggestionState({
    suggestionDraft,
    textareaRef: taRef,
    setText,
    setDismissedSlashText,
  });
  const staticAgentIds = agentPickerAgentIds?.filter(Boolean) ?? [];
  const visibleStaticAgentIds = staticAgentIds.slice(0, 3);

  const pickAgent = (id: string) => {
    resetDraftConfigValues();
    onPickAgent(id);
  };

  const notifyNoHarnessSetup = () => {
    toast.error("No harness setup", {
      description: "Open Settings to install and enable an ACP agent first.",
      action: {
        label: "Open Settings",
        onClick: () => void navigate({ to: "/settings/agents" }),
      },
    });
  };

  useEffect(() => {
    if (!disabled) taRef.current?.focus();
  }, [disabled]);

  // Paste and drop. A file paste that lands in the textarea, or anywhere on
  // the page that is not itself editable, attaches; a drop anywhere on the
  // composer card attaches. The transcript, sidebar and tool cards are where
  // focus usually is when someone reaches for Cmd+V with a screenshot.
  const transferDisabled = !!disabled || isRemote;
  const [dropActive, setDropActive] = useState(false);
  const attachTransfer = (transfer: DataTransfer | null) => {
    const files = collectTransferFiles(transfer).files;
    if (files.length === 0) return;
    void attachTransferFiles(files).then((attached) => {
      if (attached.length > 0) onUserInput(true);
    });
  };
  // The document-level registration lives as long as the composer is
  // enabled; the handler it calls is always the current render's.
  const attachTransferRef = useRef(attachTransfer);
  attachTransferRef.current = attachTransfer;
  const pasteRegistrationRef = useRef<ReturnType<typeof composerPasteRouter.register> | null>(null);
  useEffect(() => {
    if (transferDisabled) return;
    const registration = composerPasteRouter.register((clipboardData, event) => {
      const collected = collectTransferFiles(clipboardData as DataTransfer);
      if (!shouldConsumePaste(collected)) return;
      event.preventDefault();
      attachTransferRef.current(clipboardData as DataTransfer);
    });
    pasteRegistrationRef.current = registration;
    // The textarea autofocuses before this effect runs, so its focus event
    // has already passed; record it now.
    if (document.activeElement === taRef.current) registration.noteFocus();
    return () => {
      registration.unregister();
      pasteRegistrationRef.current = null;
    };
  }, [transferDisabled, sessionId]);
  const carriesFiles = (transfer: DataTransfer | null) =>
    !!transfer && Array.from(transfer.types ?? []).includes("Files");

  useEffect(() => {
    setCaret(0);
    setSessionReferences([]);
    setMentionedFileAttachmentIds(new Set());
    setDismissedMentionText(null);
    setMentionPickerIndex(0);
  }, [sessionId]);

  useEffect(() => {
    setMentionPickerIndex(0);
  }, [mentionMatch?.query, visibleMentionCandidates.length]);

  const insertCommand = (cmd: AcpAvailableCommand) => {
    // Replace whatever `/foo` token the user was typing with `/name `
    // (trailing space) so the next keystroke goes into the argument.
    // If the command takes no argument, the trailing space is harmless
    // — agents trim it.
    setText(`/${cmd.name} `);
    clearDismissal();
    requestAnimationFrame(() => taRef.current?.focus());
  };

  /** Report composer content after a programmatic change. The textarea's own
   * onChange is the only other reporter, so clearing text in code (a session
   * state switch has nothing to send) would otherwise leave the home page
   * stuck in its dismissed phase with the suggestions gone. */
  const reportComposerContent = (nextText: string) => {
    onUserInput(
      nextText.trim().length > 0
      || !!selectedSkillCommand
      || attachments.length > 0
      || annotations.length > 0,
    );
  };

  /** Shared by Tab and right-click: write the declared hint as real text and
   *  select it so the next keystroke types over it. Returns whether anything
   *  was applied. */
  const commitSlashInputHint = (hint: string): boolean => {
    const trimmed = hint.trim();
    if (!trimmed) return false;
    const applied = applySlashInputHint(text, trimmed);
    setText(applied.text);
    setCaret(applied.selectionStart);
    setDismissedHintText(null);
    reportComposerContent(applied.text);
    requestAnimationFrame(() => {
      const textarea = taRef.current;
      if (!textarea) return;
      textarea.focus();
      textarea.setSelectionRange(applied.selectionStart, applied.selectionEnd);
    });
    return true;
  };


  /** `/fork` navigates away immediately. The draft-store write has to happen
   *  before that, outside a setState updater: unmounting drops the updater
   *  and leaves `/fork` plus the command menu on the source session. */
  const clearHostForkComposer = () => {
    composerTextBySession.write(composerTextKey, "");
    setTextState("");
    reportComposerContent("");
    clearDismissal();
  };

  const pickCommand = (cmd: AcpAvailableCommand) => {
    if (isHostForkSlashCommand(cmd)) {
      clearHostForkComposer();
      onFork?.();
      return;
    }
    if (isSkillSlashCommand(cmd)) {
      selectSkillCommand(cmd);
      setText("");
      clearDismissal();
      requestAnimationFrame(() => taRef.current?.focus());
      return;
    }
    // Session-state commands (`/plan`) switch a config option locally.
    // The command text never becomes a prompt — there is nothing to send.
    // The host contract backstops a catalogue entry that lost its `_meta`.
    const configAction =
      slashCommandConfigAction(cmd) ?? hostSessionStateAction(cmd, currentAgentId);
    if (configAction) {
      if (lockedAgentId) {
        void onSetConfigOption?.(configAction.configId, configAction.value);
      } else {
        setDraftConfigValues((prev) => ({
          ...prev,
          [configAction.configId]: configAction.value,
        }));
      }
      setText("");
      reportComposerContent("");
      clearDismissal();
      requestAnimationFrame(() => taRef.current?.focus());
      return;
    }
    if (cmd.input) {
      insertCommand(cmd);
      return;
    }
    const commandText = `/${cmd.name}`;
    if (!hasHarnessSetup) {
      notifyNoHarnessSetup();
      return;
    }
    if (!canSubmitComposer({
      text: commandText,
      disabled: !!disabled,
      running,
      actionDisabled,
    })) return;
    onSubmit(
      commandText,
      undefined,
      primaryIntent,
      lockedAgentId ? {} : configValuesFromOptions(effectiveConfigOptions),
      currentEnabledAgent?.id,
      annotations,
    );
    if (!isRemote) rememberCurrentRun();
    if (sessionId) promptAnnotationStore.clear(sessionId);
    setText("");
    clearDismissal();
  };

  const pickMention = async (
    selected: ComposerMentionCandidate,
    currentCaret: number,
  ) => {
    if (selected.kind === "browse") {
      const files = await pickAttachments();
      if (files.length === 0) return;
      const inserted = consumeSessionMention(text, currentCaret);
      setText(inserted.text);
      setCaret(inserted.caret);
      setDismissedMentionText(null);
      setMentionedFileAttachmentIds((current) => new Set([
        ...current,
        ...files.map((file) => file.id),
      ]));
      onUserInput(true);
      requestAnimationFrame(() => {
        taRef.current?.focus();
        taRef.current?.setSelectionRange(inserted.caret, inserted.caret);
      });
      return;
    }
    const inserted = consumeSessionMention(text, currentCaret);
    setText(inserted.text);
    setCaret(inserted.caret);
    setDismissedMentionText(null);
    if (selected.kind === "file") {
      setMentionedFileAttachmentIds((current) => new Set(current).add(selected.attachment.id));
      addAttachments([selected.attachment]);
    } else {
      setSessionReferences((current) =>
        current.some((reference) => reference.session_id === selected.id)
          ? current
          : [...current, { session_id: selected.id, title: selected.label }],
      );
    }
    onUserInput(true);
    requestAnimationFrame(() => {
      taRef.current?.focus();
      taRef.current?.setSelectionRange(inserted.caret, inserted.caret);
    });
  };

  const removeComposerAttachment = (attachmentId: string) => {
    setMentionedFileAttachmentIds((current) => {
      if (!current.has(attachmentId)) return current;
      const next = new Set(current);
      next.delete(attachmentId);
      return next;
    });
    removeAttachment(attachmentId);
  };

  const removeLastComposerAttachment = () => {
    const last = attachments.at(-1);
    if (last) {
      setMentionedFileAttachmentIds((current) => {
        if (!current.has(last.id)) return current;
        const next = new Set(current);
        next.delete(last.id);
        return next;
      });
    }
    removeLastAttachment();
  };

  const removeTemplateField = () => {
    if (!suggestionTemplate) return;
    const replacement = removeSuggestionTemplateSlot(
      suggestionTemplate,
      suggestionSlotValue,
    );
    setSuggestionTemplate(null);
    setSuggestionSlotValue("");
    setText(replacement.text);
    requestAnimationFrame(() => {
      const textarea = taRef.current;
      if (!textarea) return;
      textarea.focus();
      textarea.setSelectionRange(replacement.caret, replacement.caret);
    });
  };

  const submitText = buildComposerSubmitText({
    text,
    selectedSkillCommand,
    suggestionTemplate,
    suggestionSlotValue,
  });

  const submitComposer = (intent: AgentMessageIntent = primaryIntent) => {
    const promptText = submitText;
    const bare = attachments.length === 0
      && annotations.length === 0
      && sessionReferences.length === 0;
    // A command whose argument is still missing arms the composer instead of
    // leaving as a prompt: Codex answers a bare `/goal` with an error turn.
    if (bare && !armedCommand) {
      const waiting = pendingArgumentCommand(promptText, composerAvailableCommands);
      // Only Goal (and later Plan-as-argument) occupy the session-state slot.
      // `/login` also declares `input`, but sending it as a prompt is correct.
      if (
        waiting
        && armedCommandSessionStatePresentation(waiting, {
          goal: t("chat.goalStatus"),
        })
      ) {
        setArmedCommand(waiting);
        setText("");
        reportComposerContent("");
        clearDismissal();
        requestAnimationFrame(() => taRef.current?.focus());
        return;
      }
    }
    // A bare session-state command (`/plan`) is a config switch even when
    // the picker was dismissed or never opened — it must not leave the app
    // as a prompt.
    if (bare && canFork && isBareHostForkText(promptText)) {
      clearHostForkComposer();
      onFork?.();
      return;
    }
    if (bare && !isRemote) {
      const stateCommand =
        composerAvailableCommands.find(
          (command) =>
            (slashCommandConfigAction(command)
              ?? hostSessionStateAction(command, currentAgentId))
            && `/${command.name}` === promptText.trim(),
        ) ??
        // The catalogue can lag behind a fast typist (agent list still
        // loading). The host contract for Codex holds regardless.
        (currentAgentId === "codex-acp" &&
        `/${HOST_PLAN_COMMAND.name}` === promptText.trim()
          ? HOST_PLAN_COMMAND
          : undefined);
      if (stateCommand) {
        pickCommand(stateCommand);
        return;
      }
    }
    const hasContent =
      promptText.trim().length > 0 ||
      attachments.length > 0 ||
      annotations.length > 0 ||
      sessionReferences.length > 0;
    if (hasContent && !hasHarnessSetup) {
      notifyNoHarnessSetup();
      return;
    }
    const action = running
      ? describeRunningMessageAction({
          agentId: currentAgentId,
          intent,
          supportsSteering,
        })
      : null;
    if (!canSubmitComposer({
      text: promptText,
      attachments,
      annotations,
      sessionReferenceCount: sessionReferences.length,
      disabled: !!disabled,
      running,
      actionDisabled: composerActionDisabled({
        runningActionDisabled: action?.disabled,
        hasHarnessSetup,
        authNeeded,
        authChecking,
      }),
    })) return;
    onSubmit(
      armedCommand ? `/${armedCommand.name} ${promptText}` : promptText,
      attachments,
      intent,
      draftConfigValues,
      currentEnabledAgent?.id,
      annotations,
      sessionReferences,
    );
    if (!isRemote) rememberCurrentRun();
    if (armedCommand) {
      armedSentRef.current = true;
      // A draft submit lands on a new session id, so leave the chip where the
      // next mount will find it.
      if (!sessionId) armedCommandBySession.set(DRAFT_ARMED_HANDOFF, armedCommand);
    }
    setText("");
    setSuggestionTemplate(null);
    setSuggestionSlotValue("");
    clearAttachments();
    setMentionedFileAttachmentIds(new Set());
    setSessionReferences([]);
    clearSelectedSkill();
    clearDismissal();
    if (sessionId) promptAnnotationStore.clear(sessionId);
  };

  const canSubmitNow = canSubmitComposer({
    text: submitText,
    attachments,
    annotations,
    sessionReferenceCount: sessionReferences.length,
    disabled: !!disabled,
    running,
    actionDisabled,
  });
  /** The run-action slot shows a stop only when there is nothing to send:
   *  a draft always keeps its send/queue meaning so Enter and the button
   *  never disagree. */
  const stopIsPrimary = !!running && !canSubmitNow;

  return (
    <div
      ref={motionRef}
      className="composer-stack-card relative w-full"
      data-composer-drop-active={dropActive ? "true" : undefined}
      onDragOver={(event) => {
        if (transferDisabled || !carriesFiles(event.dataTransfer)) return;
        event.preventDefault();
        event.dataTransfer.dropEffect = "copy";
        if (!dropActive) setDropActive(true);
      }}
      onDragLeave={(event) => {
        // Moving between the card's own children fires leave/enter pairs.
        const next = event.relatedTarget;
        if (next instanceof Node && event.currentTarget.contains(next)) return;
        setDropActive(false);
      }}
      onDrop={(event) => {
        setDropActive(false);
        if (transferDisabled || !carriesFiles(event.dataTransfer)) return;
        event.preventDefault();
        attachTransfer(event.dataTransfer);
      }}
    >
      <ComposerSurface
        data-suggestion-fill-active={suggestionFillActive ? "true" : undefined}
        className={cn(
          suggestionFillActive && "composer-suggestion-fill suggestion-fill-active",
        )}
      >
      {pendingAsk && onResolveAsk ? (
        <ComposerBrokerAsk ask={pendingAsk} onResolve={onResolveAsk} />
      ) : (
      <>
      <div className="composer-body-inset flex min-h-[var(--composer-body-min-height)] w-full flex-col items-start gap-1.5">
        {attachments.length > 0 && (
          <AttachmentPreviewStrip
            attachments={attachments}
            browserScreenshotNames={browserScreenshotNames}
            hiddenAttachmentIds={mentionedFileAttachmentIds}
            onRemove={removeComposerAttachment}
          />
        )}
        {annotations.length > 0 && (
          <ComposerAnnotationStrip
            annotations={annotations}
            attachments={attachments}
            onRemove={removeAnnotation}
          />
        )}
        {suggestionTemplate ? (
          <SuggestionTemplateEditor
            inputRef={suggestionSlotInputRef}
            template={suggestionTemplate}
            value={suggestionSlotValue}
            disabled={!!disabled || authNeeded}
            onChange={(value) => {
              onUserInput(true);
              setSuggestionSlotValue(value);
            }}
            onRemove={removeTemplateField}
            onSubmit={() => submitComposer()}
          />
        ) : (
          <div
            data-slot="composer-inline-content"
            className="flex min-h-[var(--composer-body-min-height)] w-full flex-wrap items-start gap-1.5"
          >
            <SessionReferenceStrip
              references={sessionReferences}
              onOpen={(sessionIdToOpen) => {
                void navigate({
                  to: "/chat/$sessionId",
                  params: { sessionId: sessionIdToOpen },
                });
              }}
              onRemove={(sessionIdToRemove) => {
                setSessionReferences((current) =>
                  current.filter((reference) => reference.session_id !== sessionIdToRemove));
                requestAnimationFrame(() => taRef.current?.focus());
              }}
            />
            <MentionedFileStrip
              attachments={attachments.filter((attachment) => mentionedFileAttachmentIds.has(attachment.id))}
              onOpen={(attachment) => {
                void window.backchat.uiFsOpenPath({ path: attachment.path });
              }}
              onRemove={removeComposerAttachment}
            />
            <div
              className={cn(
                "relative flex min-w-0",
                sessionReferences.length > 0 || mentionedFileAttachmentIds.size > 0
                  ? "min-w-[12rem] flex-[1_1_12rem]"
                  : "w-full",
              )}
            >
              {/* The skill token reads as part of the prompt: it occupies the
                  start of the first text line and the caret continues right
                  after it. text-indent only offsets the first line, so
                  wrapped lines reclaim the full width. */}
              {/* The harness probe reads in the placeholder's place. A real
                  element, not ::placeholder, because Chromium does not run
                  animations on the placeholder pseudo-element. */}
              {harnessProbeText && !selectedSkillCommand && !text && (
                <ShimmerText
                  role="status"
                  aria-live="polite"
                  data-composer-harness-probe="true"
                  data-composer-harness-probe-agent={currentAgentId}
                  className="pointer-events-none absolute left-0 top-0 max-w-full truncate font-chat text-body"
                >
                  {harnessProbeText}
                </ShimmerText>
              )}
              {selectedSkillCommand && (
                <span
                  ref={skillChipRef}
                  className="absolute left-0 top-0 z-[1] flex h-7 max-w-[60%] items-center"
                >
                  <SkillCommandChip
                    command={selectedSkillCommand}
                    onRemove={() => {
                      clearSelectedSkill();
                      requestAnimationFrame(() => taRef.current?.focus());
                    }}
                  />
                </span>
              )}
              {/* The command's declared hint rides along the caret as muted
                  ghost text. A mirror of the textarea's own box: the typed
                  part is transparent so the textarea paints over it, and the
                  hint starts exactly where the caret is. */}
              {slashInputGhost && !selectedSkillCommand && (
                <div
                  aria-hidden="true"
                  data-composer-slash-hint="true"
                  className="composer-input-ghost pointer-events-none absolute inset-0 z-0 overflow-hidden"
                >
                  <span className="text-transparent">{text}</span>
                  <span className="text-fg-subtle">{slashInputGhostText}</span>
                </div>
              )}
              <ComposerInput
              ref={taRef}
              aria-label={inputLabel}
              value={text}
              onChange={(e) => {
              const nextText = e.target.value;
              const nextCaret = e.target.selectionStart ?? nextText.length;
              cancelSuggestionFill();
              reportComposerContent(nextText);
                setText(nextText);
                setCaret(nextCaret);
                setDismissedMentionText(null);
                setDismissedHintText(null);
                clearDismissal();
              }}
              onClick={(e) => setCaret(e.currentTarget.selectionStart ?? text.length)}
              onContextMenu={(e) => {
                // Right-click applies the visible ghost hint (same insert as
                // Tab). No ghost → leave the OS context menu alone.
                if (!slashInputGhost || selectedSkillCommand) return;
                e.preventDefault();
                commitSlashInputHint(slashInputGhost.hint);
              }}
              onKeyUp={(e) => setCaret(e.currentTarget.selectionStart ?? text.length)}
              onFocus={() => pasteRegistrationRef.current?.noteFocus()}
              onPaste={(e) => {
                if (transferDisabled) return;
                const collected = collectTransferFiles(e.clipboardData);
                if (collected.files.length === 0) return;
                // A mixed paste keeps its text: only a files-only paste is
                // swallowed so nothing stray lands in the editor.
                if (shouldConsumePaste(collected)) e.preventDefault();
                attachTransfer(e.clipboardData);
              }}
              onKeyDown={(e) => {
              const currentCaret = e.currentTarget.selectionStart ?? text.length;
              const currentMention = resolveSessionMention(text, currentCaret);
              if (showMentionPicker && currentMention) {
                if (e.key === "ArrowDown" || e.key === "ArrowUp") {
                  e.preventDefault();
                  setMentionPickerIndex((current) => {
                    const offset = e.key === "ArrowDown" ? 1 : -1;
                    const count = visibleMentionCandidates.length;
                    return count > 0 ? (current + offset + count) % count : 0;
                  });
                  return;
                }
                if (
                  (e.key === "Enter" || e.key === "Tab") &&
                  !e.shiftKey &&
                  !e.nativeEvent.isComposing
                ) {
                  const selected = visibleMentionCandidates[mentionPickerIndex];
                  if (selected) {
                    e.preventDefault();
                    void pickMention(selected, currentCaret);
                    return;
                  }
                }
                if (e.key === "Escape") {
                  e.preventDefault();
                  setDismissedMentionText(text);
                  return;
                }
              }
              const highlightedSlashCommand =
                visibleSlashCommands[pickerIndex];
              const action = resolveComposerKeyAction({
                key: e.key,
                text,
                hasSelectedSkill: !!selectedSkillCommand,
                attachmentCount: attachments.length,
                annotationCount: annotations.length,
                sessionReferenceCount: sessionReferences.length,
                slashPickerOpen: showPicker,
                hasSlashSelection: !!highlightedSlashCommand,
                hasSlashInputHint: !!slashInputHint,
                shiftKey: e.shiftKey,
                altKey: e.altKey,
                isComposing: e.nativeEvent.isComposing,
              });

              switch (action) {
                case "remove-skill":
                  e.preventDefault();
                  clearSelectedSkill();
                  return;
                case "remove-attachment":
                  e.preventDefault();
                  removeLastComposerAttachment();
                  return;
                case "remove-session-reference":
                  e.preventDefault();
                  setSessionReferences((current) => current.slice(0, -1));
                  return;
                case "remove-annotation":
                  e.preventDefault();
                  removeLastAnnotation();
                  return;
                case "slash-next":
                  e.preventDefault();
                  movePicker("next");
                  return;
                case "slash-previous":
                  e.preventDefault();
                  movePicker("previous");
                  return;
                case "slash-pick":
                  e.preventDefault();
                  pickCommand(highlightedSlashCommand!);
                  return;
                case "slash-dismiss":
                  e.preventDefault();
                  dismissPicker();
                  // The ghost belongs to the command the picker dismissed.
                  setDismissedHintText(text);
                  return;
                case "slash-apply-hint": {
                  e.preventDefault();
                  if (!slashInputHint) return;
                  commitSlashInputHint(slashInputHint.hint);
                  return;
                }
                case "slash-dismiss-hint":
                  e.preventDefault();
                  setDismissedHintText(text);
                  return;
                case "queue":
                  // Alt+Enter: pi's follow-up gesture — wait for the turn to
                  // finish rather than steering into it.
                  e.preventDefault();
                  submitComposer("queue");
                  return;
                case "submit":
                  e.preventDefault();
                  submitComposer();
                  return;
                default:
                  return;
              }
            }}
              placeholder={
                selectedSkillCommand
                  ? t("chat.addInstructions")
                  : harnessProbeText
                    ? ""
                    : authNeeded
                      ? t("chat.signInToChat")
                      : placeholder
              }
              disabled={!!disabled || authNeeded}
              rows={1}
              style={{ textIndent: skillIndent ? `${skillIndent}px` : undefined }}
              className={cn(
                selectedSkillCommand
                  ? "min-h-[var(--control-height-compact)]"
                  : "min-h-[var(--composer-body-min-height)]",
              )}
            />
            </div>
          </div>
        )}
      </div>

      <div className="flex items-center justify-between gap-2">
        {/* The row clips so a long chip truncates instead of spilling. It was
            exactly as tall as its controls, so a focused control's outline —
            drawn 1.7px outside it — lost its top, bottom and left edges and the
            surviving right edge read as a stray background behind the button.
            The negative margin keeps the row where it was while the padding
            gives the clip box room for the ring. */}
        <div className="composer-toolbar-chip-row -m-1 flex min-w-0 flex-1 items-center overflow-hidden p-1">
          {!isRemote && <button
            type="button"
            aria-label={t("chat.attachFiles")}
            title={t("chat.attachFiles")}
            onClick={() => void pickAttachments()}
            disabled={!!disabled}
            className={cn(
              "inline-flex size-[var(--control-height-compact)] shrink-0 items-center justify-center rounded-md",
              "text-fg-muted hover:bg-[var(--control-bg-hover)] hover:text-fg",
              "disabled:text-fg-disabled disabled:hover:bg-transparent",
              "transition-colors",
            )}
          >
            <PlusIcon className="size-[var(--composer-attachment-icon-size)]" />
          </button>}
          {/* ACP config changes are valid while generating. Only actual
              composer unavailability disables the session configuration. */}
          <PermissionModeChip
            disabled={!!disabled}
            compactChips={compactChips}
            agentId={currentAgentId}
            configOptions={effectiveConfigOptions}
            harnessProbe={currentEnabledAgent}
            onSetConfigOption={(configId, value) => {
              if (lockedAgentId) return onSetConfigOption?.(configId, value);
              setDraftConfigValues((prev) => ({ ...prev, [configId]: value }));
            }}
          />
          <ComposerSessionStateSlot
            presentation={composerSessionState}
            onClear={sessionStateExit}
            clearLabel={
              composerSessionState?.kind === "goal"
                ? t("chat.exitGoal")
                : t("chat.exitPlanMode")
            }
          />
          <InlineComposerOptionControls
            // Session config options are changeable "at any point during a
            // session, whether the Agent is idle or generating a response"
            // (ACP v1 session-config-options). Gating them on `running` is
            // what made 代我批准 look present but refuse to switch mid-turn —
            // exactly when you need to loosen approvals.
            disabled={!!disabled}
            compactChips={compactChips}
            configOptions={effectiveConfigOptions}
            onSetConfigOption={(configId, value) => {
              if (lockedAgentId) return onSetConfigOption?.(configId, value);
              setDraftConfigValues((prev) => ({ ...prev, [configId]: value }));
            }}
          />
        </div>

        <div
          className="flex shrink-0 items-center gap-0.5"
          data-composer-run-actions="true"
        >
          <ComposerAuthControls
            authNeeded={authNeeded}
            refreshing={refreshAuth.isPending}
            onSignIn={() => onRequestAuth?.()}
            onRefresh={() => refreshAuth.mutate()}
          />
          {/* Agent picker — Radix DropdownMenu so the popover matches
              the app's chrome (not macOS-native blue-highlight system
              menu). Trigger shows the current agent label + chevron;
              menu lists detected agents with a check on the active one. */}
          {agentPickerLabel ? (
            <span
              className={cn(
                "inline-flex h-8 items-center gap-1.5 rounded-md px-2 text-xs text-fg-muted",
                "cursor-default select-none",
              )}
              aria-label={agentPickerLabel}
              title={agentPickerLabel}
            >
              {visibleStaticAgentIds.length > 0 && (
                <span className="flex items-center -space-x-1">
                  {visibleStaticAgentIds.map((agentId, index) => (
                    <span
                      key={`${agentId}-${index}`}
                      className={cn(
                        "inline-flex size-5 items-center justify-center rounded-full bg-bg text-fg-muted ring-1 ring-border/80",
                        "shadow-[0_1px_1px_rgb(0_0_0/0.04)]",
                      )}
                    >
                      <AgentIcon
                        agentId={agentId}
                        iconUrl={enabledAgents.find((agent) => agent.id === agentId)?.icon}
                        className="size-3.5 text-fg-muted"
                      />
                    </span>
                  ))}
                  {staticAgentIds.length > visibleStaticAgentIds.length && (
                    <span className="inline-flex size-5 items-center justify-center rounded-full bg-bg text-[10px] font-medium text-fg-muted ring-1 ring-border/80">
                      +{staticAgentIds.length - visibleStaticAgentIds.length}
                    </span>
                  )}
                </span>
              )}
              <span>{agentPickerLabel}</span>
            </span>
          ) : (
            <SessionRunChip
              disabled={!!disabled}
              compactChips={compactChips}
              locked={!!lockedAgentId || agentLocked}
              authNeeded={authNeeded}
              authChecking={authChecking}
              supportsLogout={sessionSupportsLogout || currentAgent?.auth?.supportsLogout === true}
              onOpenAuth={onRequestAuth}
              agents={enabledAgents}
              currentAgentId={currentAgentId}
              currentAgentLabel={currentEnabledAgent?.label ?? currentAgent?.label}
              configOptions={effectiveConfigOptions}
              onPickAgent={pickAgent}
              onSetConfigOption={(configId, value) => {
                if (lockedAgentId) onSetConfigOption?.(configId, value);
                else setDraftConfigValues((prev) => ({ ...prev, [configId]: value }));
              }}
              onResetConfigOptions={
                lockedAgentId ? undefined : resetCurrentRunToDefaults
              }
            />
          )}


          {/* One slot, one interaction weight: the glyph follows what Enter
              would do right now. With a draft it sends or queues; with an
              empty composer mid-run it stops the turn. Two adjacent buttons
              forced a choice between an enabled stop and a disabled send. */}
          <ComposerAction
            onClick={() => {
              if (stopIsPrimary) {
                onCancel();
                return;
              }
              submitComposer(primaryIntent);
            }}
            disabled={!stopIsPrimary && !canSubmitNow}
            data-composer-submit={stopIsPrimary ? undefined : "true"}
            data-composer-stop={stopIsPrimary ? "true" : undefined}
            aria-label={
              stopIsPrimary
                ? t("chat.stop")
                : running
                  ? primaryRunningAction?.ariaLabel
                  : t("chat.send")
            }
            title={
              stopIsPrimary
                ? t("chat.stop")
                : running
                  ? primaryRunningAction?.title
                  : t("chat.send")
            }
          >
            {stopIsPrimary ? (
              <SquareIcon className="size-3.5" />
            ) : (
              <CornerDownLeftIcon className="size-4" />
            )}
          </ComposerAction>
        </div>
      </div>
      </>
      )}
      </ComposerSurface>

      {/* These transient surfaces are siblings of the composer card, not
          children of its padded content box. Their containing block is
          therefore the exact same width as the card, so the outer edges and
          material remain aligned at every viewport size. */}
      {showPicker && (
        <ComposerSlashCommandMenu
          sections={slashCommandSections}
          selectedIndex={pickerIndex}
          onHighlight={setPickerIndex}
          onPick={pickCommand}
        />
      )}
      {showMentionPicker && (
        <ComposerSessionMentionMenu
          candidates={visibleMentionCandidates}
          selectedIndex={mentionPickerIndex}
          onHighlight={setMentionPickerIndex}
          onPick={(selected) => {
            const currentCaret = taRef.current?.selectionStart ?? text.length;
            void pickMention(selected, currentCaret);
          }}
        />
      )}
    </div>
  );
}
