import { resolveVerifiedE2eeHttpPeer } from "@t3tools/client-runtime/rpc";

export function isE2eeHttpUrl(url: string | null | undefined): boolean {
  if (!url) return false;
  try {
    const parsed = new URL(url);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return false;
    return resolveVerifiedE2eeHttpPeer(parsed) !== null;
  } catch {
    return false;
  }
}
