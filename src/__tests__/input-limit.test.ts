import { describe, expect, it } from "vitest";
import { insertLimitedText } from "../lib";

describe("insertLimitedText", () => {
  it("preserves the existing suffix when a mid-text insertion reaches the cap", () => {
    const value = "a".repeat(32);
    const next = insertLimitedText(value, 5, 5, "Z", 32);
    expect(next.text).toBe(value);
    expect(next.accepted).toBe("");
  });

  it("uses only the insertion room that remains without deleting existing text", () => {
    const value = "a".repeat(31);
    const next = insertLimitedText(value, 5, 5, "XY", 32);
    expect(next.text).toBe(`${"a".repeat(5)}X${"a".repeat(26)}`);
    expect(Array.from(next.text)).toHaveLength(32);
    expect(next.accepted).toBe("X");
  });

  it("counts emoji as Unicode code points, matching the Rust cap", () => {
    const value = "🎧".repeat(31);
    const next = insertLimitedText(value, value.length, value.length, "🎧", 32);
    expect(next.accepted).toBe("🎧");
    expect(Array.from(next.text)).toHaveLength(32);
    expect(next.caret).toBe(64);
  });

  it("replacing a selection creates room for the insertion", () => {
    const value = "a".repeat(32);
    const next = insertLimitedText(value, 5, 6, "Z", 32);
    expect(next.text).toBe(`${"a".repeat(5)}Z${"a".repeat(26)}`);
    expect(Array.from(next.text)).toHaveLength(32);
  });
});
