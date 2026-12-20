import { useAtomValue } from "@effect/atom-react";
import { errorDisplayMessage } from "@t3tools/client-runtime/errors";
import type { EnvironmentThreadShell } from "@t3tools/client-runtime/state/models";
import {
  isAtomCommandInterrupted,
  runAtomCommand,
  squashAtomCommandFailure,
} from "@t3tools/client-runtime/state/runtime";
import { resolveThreadRequest } from "@t3tools/client-runtime/state/thread-status";
import { AuthOrchestrationOperateScope } from "@t3tools/contracts";
import { msg } from "gt-i18n";
import { type StackNavigationProp, useNavigation } from "nitro-ui-navigation";
import { ScrollView, ScrollViewContent, Text, View } from "nitro-ui-renderer";

import { useMessages } from "../../i18n/messages.ts";
import type { DetailRoutes } from "../../routes.ts";
import { appAtomRegistry } from "../../state/registry.ts";
import { serverEnvironment, useEnvironmentScope } from "../../state/server.ts";
import { threadEnvironment } from "../../state/threads.ts";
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
  readonly sideChats: ReadonlyArray<EnvironmentThreadShell>;
  readonly onClose: (() => void) | null;
}) {
  const theme = useTheme();
  const m = useMessages();
  const navigation = useNavigation<StackNavigationProp<DetailRoutes>>();
  const openInspectorPreview = useThreadInspectorPreviewOpener();
  const { sideChats } = props;
  const environmentId = sideChats[0]?.environmentId ?? null;
  const canOperate = useEnvironmentScope(environmentId, AuthOrchestrationOperateScope);
  const supportsSideChatPromote = useAtomValue(
    serverEnvironment.configValueAtom(environmentId),
    (config) => config?.environment.capabilities.sideChatPromote === true,
  );
  const canPromote = canOperate && supportsSideChatPromote;

  const promoteSideChat = async (sideChat: EnvironmentThreadShell) => {
    if (!canPromote) return;
    const result = await runAtomCommand(
      appAtomRegistry,
      threadEnvironment.promoteSideChat,
      { environmentId: sideChat.environmentId, input: { threadId: sideChat.id } },
      { reportFailure: false },
    );
    if (result._tag === "Success") {
      props.onClose?.();
      navigation.push("Thread", {
        environmentId: sideChat.environmentId,
        threadId: sideChat.id,
        title: sideChat.title,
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
            const needs = resolveThreadRequest(sideChat);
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
                  if (id === "promote") void promoteSideChat(sideChat);
                  if (id === "delete") void confirmDeleteThread(sideChat);
                }}
              >
                <Pressable
                  onPress={() => {
                    props.onClose?.();
                    if (openInspectorPreview !== null) {
                      openInspectorPreview({
                        type: "thread",
                        environmentId: sideChat.environmentId,
                        threadId: sideChat.id,
                        title: sideChat.title,
                      });
                      return;
                    }
                    navigation.push("Thread", {
                      environmentId: sideChat.environmentId,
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
      {props.onClose ? (
        <Pressable
          onPress={props.onClose}
          layout={{ width: 32, height: 32, justifyContent: "center", alignItems: "center" }}
        >
          <Icon name="xmark" size={11} color={theme.secondary} />
        </Pressable>
      ) : null}
    </View>
  );
}
