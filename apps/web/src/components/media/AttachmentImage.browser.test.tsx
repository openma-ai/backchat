import {
  clearVerifiedE2eeHttpPeers,
  registerVerifiedE2eeHttpPeer,
} from "@t3tools/client-runtime/rpc";
import { act, render, type Screen } from "../../../test/render";
import { expect, it, vi } from "vite-plus/test";
import { resetE2eeMediaCacheForTests } from "../../assets/e2eeMediaUrl";
import { AttachmentImage } from "./AttachmentImage";
import { decodeImagePreview } from "../files/decodeImagePreview";

vi.mock("../files/decodeImagePreview", () => ({
  decodeImagePreview: vi.fn(),
}));

const revokeUrl = vi.fn();
const bitmap = new Blob(["png"], { type: "image/png" });

function setup() {
  revokeUrl.mockReset();
  vi.mocked(decodeImagePreview).mockReset().mockResolvedValue(bitmap);
}

function image(screen: Screen) {
  const img = screen.container.querySelector("img");
  expect(img).not.toBeNull();
  return img!;
}

// Stands in for the browser failing to decode the current source.
async function failDecode(screen: Screen) {
  const img = image(screen);
  await act(() => {
    img.dispatchEvent(new Event("error"));
  });
  await act(() => vi.dynamicImportSettled());
  return img;
}

it.each([
  { name: "photo.HEIC", mimeType: undefined, heif: true },
  { name: "scan.TIFF", mimeType: undefined, heif: false },
])(
  "converts $name after native decoding fails and releases its preview",
  async ({ name, mimeType, heif }) => {
    setup();
    using _createUrl = vi.spyOn(URL, "createObjectURL").mockReturnValue("blob:jpeg");
    using _revokeUrl = vi.spyOn(URL, "revokeObjectURL").mockImplementation(revokeUrl);
    await using screen = await render(
      <AttachmentImage src="https://environment.test/photo" name={name} mimeType={mimeType} />,
    );
    expect(decodeImagePreview).not.toHaveBeenCalled();
    await failDecode(screen);
    expect(image(screen).getAttribute("src")).toBe("blob:jpeg");
    expect(decodeImagePreview).toHaveBeenCalledWith(
      "https://environment.test/photo",
      heif,
      expect.any(AbortSignal),
      false,
    );
    await screen.unmount();
    expect(revokeUrl).toHaveBeenCalledWith("blob:jpeg");
  },
);

it("routes remote assets for verified E2EE peers through e2eeFetch into a blob URL", async () => {
  setup();
  using _cleanup = {
    [Symbol.dispose]() {
      clearVerifiedE2eeHttpPeers();
      resetE2eeMediaCacheForTests();
    },
  };
  const rpc = await import("@t3tools/client-runtime/rpc");
  using fetchSpy = vi
    .spyOn(rpc, "e2eeFetch")
    .mockResolvedValue(
      new Response(bitmap, { status: 200, headers: { "content-type": "image/png" } }),
    );
  registerVerifiedE2eeHttpPeer({
    httpBaseUrl: "https://bc-strict.openma.ai",
    environmentId: "env-strict-e2ee",
    verified: {
      fingerprint: "fp-test",
      httpX25519Pub: new Uint8Array(32).fill(7),
    },
  });
  using _createUrl = vi.spyOn(URL, "createObjectURL").mockReturnValue("blob:e2ee-img");
  using _revokeUrl = vi.spyOn(URL, "revokeObjectURL").mockImplementation(revokeUrl);

  await using screen = await render(
    <AttachmentImage
      src="https://bc-strict.openma.ai/api/assets/att-1?ticket=t"
      name="photo.png"
      mimeType="image/png"
    />,
  );
  await vi.waitFor(() => {
    expect(image(screen).getAttribute("src")).toBe("blob:e2ee-img");
  });
  expect(fetchSpy).toHaveBeenCalledWith("https://bc-strict.openma.ai/api/assets/att-1?ticket=t");
});
