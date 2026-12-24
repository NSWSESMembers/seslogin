import { beforeEach, describe, expect, it } from "vitest";
import {
  markKeyEnrolled,
  readAppSettings,
  storedProfileName,
} from "./kioskSettings";

beforeEach(() => {
  localStorage.clear();
});

describe("kioskSettings", () => {
  it("records key mode, keeping the other settings", () => {
    localStorage.setItem("kiosk_lobby", JSON.stringify({ other: "kept" }));
    markKeyEnrolled("lobby");
    expect(readAppSettings("lobby")).toEqual({
      authMode: "key",
      other: "kept",
    });
  });

  it("finds a stored profile whatever the URL's case", () => {
    markKeyEnrolled("Default");
    expect(storedProfileName("default")).toBe("Default");
    expect(storedProfileName("DEFAULT")).toBe("Default");
    expect(storedProfileName("lobby")).toBe("lobby");
  });
});
