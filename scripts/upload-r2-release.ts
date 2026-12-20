#!/usr/bin/env node
// oxlint-disable effecttsgo/global-console, effecttsgo/global-date, effecttsgo/global-fetch, effecttsgo/global-timers, effecttsgo/node-builtin-import -- standalone zero-dependency CLI script for uploading release assets to Cloudflare R2.
/**
 * Zero-dependency Cloudflare R2 S3-compatible uploader (SigV4 + parallel multipart for large binaries).
 * Uploads release assets first and YAML update manifests last so auto-update feeds are atomic.
 */
import * as NodeCrypto from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";

const MULTIPART_THRESHOLD_BYTES = 20 * 1024 * 1024;
const PART_SIZE_BYTES = 16 * 1024 * 1024;
const PART_CONCURRENCY = 4;

interface R2Config {
  readonly accountId: string;
  readonly accessKeyId: string;
  readonly secretAccessKey: string;
  readonly bucket: string;
  readonly prefix: string;
}

function sha256Hex(data: Uint8Array | string): string {
  return NodeCrypto.createHash("sha256").update(data).digest("hex");
}

function hmac(key: Uint8Array | string, data: string): Buffer {
  return NodeCrypto.createHmac("sha256", key).update(data).digest();
}

function encodeS3Path(key: string): string {
  return key
    .split("/")
    .map((segment) => encodeURIComponent(segment))
    .join("/");
}

function guessContentType(filename: string): string {
  if (filename.endsWith(".yml") || filename.endsWith(".yaml")) return "text/yaml; charset=utf-8";
  if (filename.endsWith(".json")) return "application/json; charset=utf-8";
  if (filename.endsWith(".zip")) return "application/zip";
  return "application/octet-stream";
}

function signR2Request(input: {
  readonly config: R2Config;
  readonly method: string;
  readonly key: string;
  readonly query?: ReadonlyArray<readonly [string, string]>;
  readonly body: Uint8Array;
  readonly contentType?: string;
}): { readonly url: string; readonly headers: Record<string, string> } {
  const host = `${input.config.accountId}.r2.cloudflarestorage.com`;
  const canonicalUri = `/${encodeURIComponent(input.config.bucket)}/${encodeS3Path(input.key)}`;
  const sortedQuery = [...(input.query ?? [])].toSorted(
    (a, b) => a[0].localeCompare(b[0]) || a[1].localeCompare(b[1]),
  );
  const canonicalQuery = sortedQuery
    .map(([k, v]) => `${encodeURIComponent(k)}=${encodeURIComponent(v)}`)
    .join("&");

  const now = new Date();
  const amzDate = now.toISOString().replace(/[:-]|\.\d{3}/gu, "");
  const dateStamp = amzDate.slice(0, 8);
  const payloadHash = sha256Hex(input.body);

  const headersMap: Record<string, string> = {
    host,
    "x-amz-content-sha256": payloadHash,
    "x-amz-date": amzDate,
    ...(input.contentType ? { "content-type": input.contentType } : {}),
  };

  const sortedHeaderKeys = Object.keys(headersMap).toSorted();
  const canonicalHeaders = sortedHeaderKeys.map((k) => `${k}:${headersMap[k]}\n`).join("");
  const signedHeaders = sortedHeaderKeys.join(";");

  const canonicalRequest = [
    input.method,
    canonicalUri,
    canonicalQuery,
    canonicalHeaders,
    signedHeaders,
    payloadHash,
  ].join("\n");

  const credentialScope = `${dateStamp}/auto/s3/aws4_request`;
  const stringToSign = [
    "AWS4-HMAC-SHA256",
    amzDate,
    credentialScope,
    sha256Hex(canonicalRequest),
  ].join("\n");

  const kDate = hmac(`AWS4${input.config.secretAccessKey}`, dateStamp);
  const kRegion = hmac(kDate, "auto");
  const kService = hmac(kRegion, "s3");
  const kSigning = hmac(kService, "aws4_request");
  const signature = NodeCrypto.createHmac("sha256", kSigning).update(stringToSign).digest("hex");

  const authorization = `AWS4-HMAC-SHA256 Credential=${input.config.accessKeyId}/${credentialScope}, SignedHeaders=${signedHeaders}, Signature=${signature}`;
  const url = `https://${host}${canonicalUri}${canonicalQuery ? `?${canonicalQuery}` : ""}`;
  return {
    url,
    headers: {
      ...headersMap,
      authorization,
    },
  };
}

async function putSmallObject(config: R2Config, key: string, filePath: string): Promise<void> {
  const body = NodeFS.readFileSync(filePath);
  const signed = signR2Request({
    config,
    method: "PUT",
    key,
    body,
    contentType: guessContentType(filePath),
  });
  const res = await fetch(signed.url, {
    method: "PUT",
    headers: signed.headers,
    body,
  });
  if (!res.ok) {
    throw new Error(`R2 PUT ${key} failed (${res.status}): ${await res.text()}`);
  }
}

async function putMultipartObject(config: R2Config, key: string, filePath: string): Promise<void> {
  const totalSize = NodeFS.statSync(filePath).size;
  const initSigned = signR2Request({
    config,
    method: "POST",
    key,
    query: [["uploads", ""]],
    body: new Uint8Array(),
    contentType: guessContentType(filePath),
  });
  const initRes = await fetch(initSigned.url, {
    method: "POST",
    headers: initSigned.headers,
  });
  if (!initRes.ok) {
    throw new Error(
      `R2 CreateMultipartUpload ${key} failed (${initRes.status}): ${await initRes.text()}`,
    );
  }
  const initXml = await initRes.text();
  const uploadIdMatch = /<UploadId>([^<]+)<\/UploadId>/u.exec(initXml);
  if (!uploadIdMatch?.[1]) {
    throw new Error(`R2 CreateMultipartUpload missing UploadId for ${key}`);
  }
  const uploadId = uploadIdMatch[1];

  const totalParts = Math.ceil(totalSize / PART_SIZE_BYTES);
  const etags = new Array<string>(totalParts);
  const fd = NodeFS.openSync(filePath, "r");

  try {
    let nextPart = 0;
    const worker = async () => {
      while (nextPart < totalParts) {
        const partIdx = nextPart;
        nextPart += 1;
        const partNumber = partIdx + 1;
        const offset = partIdx * PART_SIZE_BYTES;
        const length = Math.min(PART_SIZE_BYTES, totalSize - offset);
        const buf = Buffer.allocUnsafe(length);
        NodeFS.readSync(fd, buf, 0, length, offset);

        let lastErr: unknown;
        for (let attempt = 1; attempt <= 3; attempt += 1) {
          try {
            const signed = signR2Request({
              config,
              method: "PUT",
              key,
              query: [
                ["partNumber", String(partNumber)],
                ["uploadId", uploadId],
              ],
              body: buf,
            });
            const res = await fetch(signed.url, {
              method: "PUT",
              headers: signed.headers,
              body: buf,
            });
            if (!res.ok) {
              throw new Error(`part ${partNumber} HTTP ${res.status}: ${await res.text()}`);
            }
            const etag = res.headers.get("etag");
            if (!etag) throw new Error(`part ${partNumber} missing ETag`);
            etags[partIdx] = etag;
            lastErr = undefined;
            break;
          } catch (err) {
            lastErr = err;
            await new Promise((r) => setTimeout(r, attempt * 1000));
          }
        }
        if (lastErr !== undefined) throw lastErr;
      }
    };

    await Promise.all(
      Array.from({ length: Math.min(PART_CONCURRENCY, totalParts) }, () => worker()),
    );

    const completeXml = [
      "<CompleteMultipartUpload>",
      ...etags.map(
        (etag, idx) => `<Part><PartNumber>${idx + 1}</PartNumber><ETag>${etag}</ETag></Part>`,
      ),
      "</CompleteMultipartUpload>",
    ].join("");
    const completeBody = Buffer.from(completeXml, "utf8");
    const completeSigned = signR2Request({
      config,
      method: "POST",
      key,
      query: [["uploadId", uploadId]],
      body: completeBody,
      contentType: "application/xml",
    });
    const completeRes = await fetch(completeSigned.url, {
      method: "POST",
      headers: completeSigned.headers,
      body: completeBody,
    });
    if (!completeRes.ok) {
      throw new Error(
        `R2 CompleteMultipartUpload ${key} failed (${completeRes.status}): ${await completeRes.text()}`,
      );
    }
  } catch (err) {
    const abortSigned = signR2Request({
      config,
      method: "DELETE",
      key,
      query: [["uploadId", uploadId]],
      body: new Uint8Array(),
    });
    await fetch(abortSigned.url, { method: "DELETE", headers: abortSigned.headers }).catch(
      () => {},
    );
    throw err;
  } finally {
    NodeFS.closeSync(fd);
  }
}

async function main() {
  const files = process.argv.slice(2).filter((p) => p.length > 0 && NodeFS.existsSync(p));
  if (files.length === 0) {
    throw new Error("Usage: node scripts/upload-r2-release.ts <file1> [file2 ...]");
  }
  const accountId = process.env.R2_ACCOUNT_ID?.trim() ?? "";
  const accessKeyId = process.env.R2_ACCESS_KEY_ID?.trim() ?? "";
  const secretAccessKey = process.env.R2_SECRET_ACCESS_KEY?.trim() ?? "";
  const bucket = process.env.R2_RELEASES_BUCKET?.trim() || "backchat-releases";
  const prefix = (process.env.R2_RELEASES_PREFIX?.trim() || "desktop-updates/").replace(
    /^\/+/u,
    "",
  );
  if (!accountId || !accessKeyId || !secretAccessKey) {
    throw new Error("R2_ACCOUNT_ID, R2_ACCESS_KEY_ID, and R2_SECRET_ACCESS_KEY are required");
  }

  const config: R2Config = { accountId, accessKeyId, secretAccessKey, bucket, prefix };
  // Upload immutable binaries/blockmaps first, manifests (.yml) last for atomic cutover.
  const sorted = [...files].toSorted((a, b) => {
    const aManifest = a.endsWith(".yml") ? 1 : 0;
    const bManifest = b.endsWith(".yml") ? 1 : 0;
    return aManifest - bManifest || a.localeCompare(b);
  });

  for (const filePath of sorted) {
    const name = NodePath.basename(filePath);
    const size = NodeFS.statSync(filePath).size;
    const key = `${prefix}${name}`;
    const start = Date.now();
    if (size >= MULTIPART_THRESHOLD_BYTES) {
      await putMultipartObject(config, key, filePath);
    } else {
      await putSmallObject(config, key, filePath);
    }
    const elapsedSec = ((Date.now() - start) / 1000).toFixed(1);
    const mb = (size / (1024 * 1024)).toFixed(2);
    console.log(`Uploaded ${name} (${mb} MiB) -> r2://${bucket}/${key} in ${elapsedSec}s`);
  }
}

void main().catch((err) => {
  console.error(err instanceof Error ? err.message : String(err));
  process.exit(1);
});
