import { useAtomValue } from "@effect/atom-react";
import * as Effect from "effect/Effect";
import { Atom, AsyncResult } from "effect/reactivity";
import { Image } from "expo-image";
import { useIsFocused } from "@react-navigation/native";
import type { VideoThumbnail } from "expo-video";
import { useState } from "react";
import { StyleSheet } from "react-native";

import { downloadAttachmentForPreview } from "../lib/attachmentDownload";
import { isE2eeHttpUrl } from "../lib/e2eeHttpUrl";
import type { DraftComposerFileAttachment } from "../lib/composerImages";
import { loadLocalAttachmentPreview } from "../lib/localAttachmentPreview";
import { cachedVideoThumbnail, loadVideoThumbnail } from "../lib/videoThumbnails";

interface VideoThumbnailTarget {
  readonly cacheKey: string;
  readonly source: string | DraftComposerFileAttachment;
}

// Plain-object keys compare structurally (Effect `Equal`/`Hash`).
const videoThumbnailAtom = Atom.family((target: VideoThumbnailTarget) =>
  Atom.make(
    Effect.promise((signal) =>
      loadVideoThumbnail(
        target.cacheKey,
        async (sourceSignal) => {
          if (typeof target.source !== "string") {
            return loadLocalAttachmentPreview(target.source, sourceSignal);
          }
          if (!isE2eeHttpUrl(target.source)) {
            return { uri: target.source, dispose: () => undefined };
          }
          const downloaded = await downloadAttachmentForPreview({
            url: target.source,
            attachment: { name: "video.mp4", mimeType: "video/mp4" },
            signal: sourceSignal,
          });
          return downloaded
            ? { uri: downloaded.uri, dispose: downloaded.dispose }
            : { uri: target.source, dispose: () => undefined };
        },
        signal,
      ),
    ),
  ).pipe(Atom.withLabel(`video-thumbnail:${target.cacheKey}`)),
);

const noVideoThumbnail = Atom.make(AsyncResult.initial<VideoThumbnail | null>()).pipe(
  Atom.withLabel("video-thumbnail:none"),
);

export function VideoThumbnailImage(props: {
  readonly cacheKey: string;
  readonly source: string | DraftComposerFileAttachment | null;
  readonly contentFit?: "cover" | "contain";
}) {
  const { cacheKey, source } = props;
  // Extraction starts only while the screen is focused; leaving it skips queued loads.
  const isFocused = useIsFocused();
  const loaded = useAtomValue(
    source && isFocused ? videoThumbnailAtom({ cacheKey, source }) : noVideoThumbnail,
  );
  const thumbnail =
    (loaded._tag === "Success" ? loaded.value : null) ?? cachedVideoThumbnail(cacheKey);

  // iOS draws a frame object the moment its prop is set, with the contentFit the view has then,
  // and a later contentFit never refits it. Send the frame after mount so contentFit is set first.
  const [laidOut, setLaidOut] = useState(false);
  return (
    <Image
      onLayout={() => setLaidOut(true)}
      source={laidOut ? thumbnail : null}
      style={StyleSheet.absoluteFill}
      contentFit={props.contentFit ?? "cover"}
      recyclingKey={cacheKey}
      accessible={false}
    />
  );
}
