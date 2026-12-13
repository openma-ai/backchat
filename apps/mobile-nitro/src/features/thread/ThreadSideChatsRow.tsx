import { useAtomValue } from "@effect/atom-react";
import { errorDisplayMessage } from "@t3tools/client-runtime/errors";
import {
  isAtomCommandInterrupted,
  runAtomCommand,
  squashAtomCommandFailure,
} from "@t3tools/client-runtime/state/runtime";
import {
  AuthOrchestrationOperateScope,
  type EnvironmentId,
  type ThreadId,
} from "@t3tools/contracts";
import { msg } from "gt-i18n";
import { useMemo } from "react";
import { type StackNavigationProp, useNavigation } from "nitro-ui-navigation";
import { ScrollView, ScrollViewContent, Text, View } from "nitro-ui-renderer";

import { useMessages } from "../../i18n/messages.ts";
import type { DetailRoutes } from "../../routes.ts";
import { appAtomRegistry } from "../../state/registry.ts";
import { serverEnvironment, useEnvironmentScope } from "../../state/server.ts";
import { environmentThreadShells, threadEnvironment } from "../../state/threads.ts";
import { ContextMenu } from "../../ui/ContextMenu.tsx";
import { Icon } from "../../ui/Icon.tsx";
import { Pressable } from "../../ui/Pressable.tsx";
import { useTheme } from "../../ui/theme.ts";
import { showAlert } from "../../ui/uikit.ts";
import { confirmDeleteThread } from "../home/threadListActions.ts";
import { useThreadInspectorPreviewOpener } from "./threadInspectorContext.ts";

/**
 * apps/mobile's ThreadSideChatsRow: the parent thread's side chats. Each opens as a normal thread
 * so its approvals and questions can be answered; a long press promotes or deletes one.
 */
export function ThreadSideChatsRow(props: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
}) {
  const theme = useTheme();
  const m = useMessages();
  const navigation = useNavigation<StackNavigationProp<DetailRoutes>>();
  const openInspectorPreview = useThreadInspectorPreviewOpener();
  const ref = useMemo(
    () => ({ environmentId: props.environmentId, threadId: props.threadId }),
    [props.environmentId, props.threadId],
  );
  const sideChats = useAtomValue(environmentThreadShells.sideChatsAtom(ref));
  const canOperate = useEnvironmentScope(props.environmentId, AuthOrchestrationOperateScope);
  const supportsSideChatPromote = useAtomValue(
    serverEnvironment.configValueAtom(props.environmentId),
    (config) => config?.environment.capabilities.sideChatPromote === true,
  );
  const canPromote = canOperate && supportsSideChatPromote;

  const promoteSideChat = async (sideChatId: ThreadId, title: string) => {
    if (!canPromote) return;
    const result = await runAtomCommand(
      appAtomRegistry,
      threadEnvironment.promoteSideChat,
      { environmentId: props.environmentId, input: { threadId: sideChatId } },
      { reportFailure: false },
    );
    if (result._tag === "Success") {
      navigation.push("Thread", {
        environmentId: props.environmentId,
        threadId: sideChatId,
        title,
        subtitle: "",
      });
    } else if (!isAtomCommandInterrupted(result)) {
      const error = squashAtomCommandFailure(result);
      void showAlert(
        m(msg("Could not promote side chat")),
        error instanceof Error
          ? (errorDisplayMessage(error, m) ?? error.message)
          : m(msg("The side chat could not be promoted.")),
      );
    }
  };

  if (sideChats.length === 0) return null;

  return (
    <View
      layout={{
        flexDirection: "row",
        alignItems: "center",
        gap: 8,
        paddingTop: 4,
        paddingBottom: 4,
        paddingLeft: 4,
      }}
    >
      <Icon name="bubble.left.and.bubble.right" size={12} color={theme.muted} />
      <Text fontSize={12} color={theme.muted}>
        {m(msg("Side chats"))}
      </Text>
      <ScrollView
        showsHorizontalScrollIndicator={false}
        contentInsetAdjustmentBehavior="never"
        layout={{ flex: 1, flexDirection: "row", height: 28 }}
      >
        <ScrollViewContent
          layout={{
            flexDirection: "row",
            alignItems: "center",
            gap: 6,
            paddingRight: 12,
          }}
        >
          {sideChats.map((sideChat) => {
            const needs =
              sideChat.hasPendingApprovals || sideChat.pendingSubagentRequest === "approval"
                ? "approval"
                : sideChat.hasPendingUserInput || sideChat.pendingSubagentRequest
                  ? "input"
                  : null;
            return (
              <ContextMenu
                key={sideChat.id}
                items={[
                  ...(canPromote
                    ? [
                        {
                          id: "promote",
                          title: m(msg("Promote to thread")),
                          systemImage: "arrow.up.forward.square",
                        },
                      ]
                    : []),
                  {
                    id: "delete",
                    title: m(msg("Delete side chat")),
                    systemImage: "trash",
                    destructive: true,
                  },
                ]}
                onSelect={(id) => {
                  if (id === "promote") void promoteSideChat(sideChat.id, sideChat.title);
                  if (id === "delete") void confirmDeleteThread(sideChat);
                }}
              >
                <Pressable
                  onPress={() => {
                    if (openInspectorPreview !== null) {
                      openInspectorPreview({
                        type: "thread",
                        environmentId: props.environmentId,
                        threadId: sideChat.id,
                        title: sideChat.title,
                      });
                      return;
                    }
                    navigation.push("Thread", {
                      environmentId: props.environmentId,
                      threadId: sideChat.id,
                      title: sideChat.title,
                      subtitle: "",
                    });
                  }}
                  layout={{
                    maxWidth: 192,
                    height: 26,
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 6,
                    paddingLeft: 10,
                    paddingRight: 10,
                  }}
                  style={{ background: theme.subtle, cornerRadius: 13 }}
                >
                  {needs === null ? null : (
                    <View
                      layout={{ width: 6, height: 6 }}
                      style={{
                        background: needs === "approval" ? theme.warningForeground : theme.input,
                        cornerRadius: 3,
                      }}
                    />
                  )}
                  <Text
                    fontSize={12}
                    color={theme.foreground}
                    numberOfLines={1}
                    iosRenderer="label"
                    layout={{ flexShrink: 1 }}
                  >
                    {sideChat.title}
                  </Text>
                </Pressable>
              </ContextMenu>
            );
          })}
        </ScrollViewContent>
      </ScrollView>
    </View>
  );
}
