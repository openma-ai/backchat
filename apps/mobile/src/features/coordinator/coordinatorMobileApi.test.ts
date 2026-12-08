import { describe, expect, it } from "vite-plus/test";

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

  it("joins coordinator endpoint URLs cleanly and sets bearer auth header", () => {
    expect(
      buildCoordinatorEndpointUrl("https://env.backchat.test///", "/api/coordinator/pulse"),
    ).toBe("https://env.backchat.test/api/coordinator/pulse");
    expect(
      buildCoordinatorAuthHeaders({ bearerToken: "secret-123", dpopAccessToken: undefined }),
    ).toEqual({
      "content-type": "application/json",
      authorization: "Bearer secret-123",
    });
  });
});
