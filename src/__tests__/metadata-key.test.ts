import { describe, expect, it } from "vitest";
import { metadataKey } from "../lib";

describe("metadataKey", () => {
  it("matches spelling variants the history backend aggregates together", () => {
    expect(metadataKey(" Song ")).toBe(metadataKey("song"));
    expect(metadataKey(" Éxitos ")).toBe(metadataKey("éxitos"));
  });
});
