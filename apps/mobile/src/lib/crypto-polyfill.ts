// Hermes does not expose WebCrypto's globalThis.crypto.getRandomValues, which @noble/hashes
// reads for zero-knowledge E2EE handshakes and sealed HTTP requests.
import { getRandomValues as expoGetRandomValues, randomUUID } from "expo-crypto";

function getRandomValues<T extends ArrayBufferView | null>(array: T): T {
  if (array === null) {
    return array;
  }
  const view =
    array instanceof DataView
      ? new Uint8Array(array.buffer, array.byteOffset, array.byteLength)
      : (array as Parameters<typeof expoGetRandomValues>[0]);
  expoGetRandomValues(view);
  return array;
}

const existingCrypto = globalThis.crypto;
if (existingCrypto === undefined) {
  // Hermes may declare `crypto` as a non-configurable global holding undefined, so assign it.
  (globalThis as { crypto: unknown }).crypto = {
    getRandomValues,
    randomUUID,
  };
} else if (typeof existingCrypto.getRandomValues !== "function") {
  Object.defineProperty(existingCrypto, "getRandomValues", {
    value: getRandomValues,
    configurable: true,
    writable: true,
  });
  if (typeof existingCrypto.randomUUID !== "function") {
    Object.defineProperty(existingCrypto, "randomUUID", {
      value: randomUUID,
      configurable: true,
      writable: true,
    });
  }
}
