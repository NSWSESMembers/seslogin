/** eg "Monday 28 December 2026 14:05 AEDT" */
export const DEFAULT_CLOCK_FORMAT = "dddd D MMMM YYYY HH:mm z";

/** Config `clock`: `true` is the default format, text a custom one, anything else off. */
export function clockFormatFromConfig(value: unknown): string | null {
  if (typeof value === "string") {
    return value.trim() ? value : DEFAULT_CLOCK_FORMAT;
  }
  return value === true ? DEFAULT_CLOCK_FORMAT : null;
}

const TOKENS =
  /\[([^\]]*)\]|YYYY|YY|MMMM|MMM|MM|M|dddd|ddd|DD|D|HH|H|hh|h|mm|ss|A|a|z/g;

const pad = (n: number) => String(n).padStart(2, "0");

// Fixed to en-AU: other locales name Australian zones "GMT+11" rather than "AEDT".
function part(
  date: Date,
  type: "weekday" | "month" | "timeZoneName",
  style: "long" | "short",
): string {
  return (
    new Intl.DateTimeFormat("en-AU", { [type]: style })
      .formatToParts(date)
      .find((p) => p.type === type)?.value ?? ""
  );
}

/** Formats in the device's time zone. Text in [square brackets] is kept as is. */
export function formatClock(date: Date, format: string): string {
  const hour12 = date.getHours() % 12 || 12;
  const meridiem = date.getHours() < 12 ? "am" : "pm";
  return format.replace(TOKENS, (token, literal?: string) => {
    if (literal !== undefined) {
      return literal;
    }
    switch (token) {
      case "YYYY":
        return String(date.getFullYear());
      case "YY":
        return pad(date.getFullYear() % 100);
      case "MMMM":
        return part(date, "month", "long");
      case "MMM":
        return part(date, "month", "short");
      case "MM":
        return pad(date.getMonth() + 1);
      case "M":
        return String(date.getMonth() + 1);
      case "dddd":
        return part(date, "weekday", "long");
      case "ddd":
        return part(date, "weekday", "short");
      case "DD":
        return pad(date.getDate());
      case "D":
        return String(date.getDate());
      case "HH":
        return pad(date.getHours());
      case "H":
        return String(date.getHours());
      case "hh":
        return pad(hour12);
      case "h":
        return String(hour12);
      case "mm":
        return pad(date.getMinutes());
      case "ss":
        return pad(date.getSeconds());
      case "A":
        return meridiem.toUpperCase();
      case "a":
        return meridiem;
      default:
        return part(date, "timeZoneName", "short");
    }
  });
}
