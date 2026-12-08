import { describe, expect, it, vi } from "vite-plus/test";

import {
  buildCoordinatorAuthHeaders,
  buildCoordinatorEndpointUrl,
  stewardAvatarBadge,
} from "./coordinatorMobileApi";

describe("coordinatorMobileApi", () => {
  it("builds deterministic Grok-Bot-style steward avatar badges", () => {
    const a = stewardAvatarBadge("mabox-core");
    const b = stewardAvatarBadge("mabox-core");
    expect(a).toEqual(b);
    expect(a.letters).toBe("MC");
    expect(stewardAvatarBadge("Backchat").letters).toBe("BA");
  });

  it("joins coordinator endpoint URLs cleanly and sets bearer auth header", async () => {
    expect(
      buildCoordinatorEndpointUrl("https://env.backchat.test///", "/api/coordinator/pulse"),
    ).toBe("https://env.backchat.test/api/coordinator/pulse");
    await expect(
      buildCoordinatorAuthHeaders({ bearerToken: "secret-123", dpopAccessToken: undefined }),
    ).resolves.toEqual({
      "content-type": "application/json",
      authorization: "Bearer secret-123",
    });
  });

  it("signs DPoP proof and sets DPoP authorization scheme for DPoP connections", async () => {
    const signDpopProof = vi.fn(async () => "signed.dpop.jwt");
    const headers = await buildCoordinatorAuthHeaders(
      { bearerToken: null, dpopAccessToken: "dpop-access-123" },
      {
        method: "post",
        url: "https://env.backchat.test/api/coordinator/issues",
        signDpopProof,
      },
    );

    expect(signDpopProof).toHaveBeenCalledWith({
      method: "POST",
      url: "https://env.backchat.test/api/coordinator/issues",
      accessToken: "dpop-access-123",
    });
    expect(headers).toEqual({
      "content-type": "application/json",
      authorization: "DPoP dpop-access-123",
      dpop: "signed.dpop.jwt",
    });
  });
});
