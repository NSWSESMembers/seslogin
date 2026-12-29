import { describe, expect, it } from "vitest";
import {
  clockFormatFromConfig,
  DEFAULT_CLOCK_FORMAT,
  formatClock,
} from "./clockFormat";

const afternoon = new Date(2026, 11, 7, 14, 5, 9);

describe("formatClock", () => {
  it("shows weekday, date, 24-hour time and time zone by default", () => {
    const text = formatClock(afternoon, DEFAULT_CLOCK_FORMAT);
    expect(text).toMatch(/^Monday 7 December 2026 14:05 \S+$/);
  });

  it.each([
    ["ddd DD/MM/YY", "Mon 07/12/26"],
    ["D/M/YYYY h:mm a", "7/12/2026 2:05 pm"],
    ["hh:mm:ss A", "02:05:09 PM"],
    ["[Today is] dddd", "Today is Monday"],
  ])("formats %s", (format, expected) => {
    expect(formatClock(afternoon, format)).toBe(expected);
  });

  it("handles midnight in both clocks", () => {
    const midnight = new Date(2026, 0, 1, 0, 0);
    expect(formatClock(midnight, "HH:mm H h a")).toBe("00:00 0 12 am");
  });
});

describe("clockFormatFromConfig", () => {
  it.each([
    [undefined, null],
    [null, null],
    [1, null],
    [true, DEFAULT_CLOCK_FORMAT],
    ["", DEFAULT_CLOCK_FORMAT],
    ["  ", DEFAULT_CLOCK_FORMAT],
    ["HH:mm", "HH:mm"],
    [false, null],
  ])("reads %j as %j", (value, expected) => {
    expect(clockFormatFromConfig(value)).toBe(expected);
  });
});
