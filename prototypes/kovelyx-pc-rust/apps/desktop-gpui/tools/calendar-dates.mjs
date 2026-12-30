// Regenerate the weekday, month and date patterns in src/calendar_dates.json.
// Run `node tools/calendar-dates.mjs` from apps/desktop-gpui.
import { readdirSync, writeFileSync } from "node:fs";

const here = new URL(".", import.meta.url);
const codes = readdirSync(new URL("../../../assets/i18n", here)).map((file) => file.replace(".json", ""));
const range = (count) => Array.from({ length: count }, (_, n) => n);
const date = (month, day) => new Date(Date.UTC(2026, month, day));
// 5 January 2026 is a Monday.
const weekdays = range(7).map((n) => date(0, 5 + n));
// 5 March 2026 at 09:06:07, morning and afternoon.
const morning = new Date(Date.UTC(2026, 2, 5, 9, 6, 7));
const afternoon = new Date(Date.UTC(2026, 2, 5, 16, 6, 7));

function language(code) {
  const parts = (options, at) => new Intl.DateTimeFormat(code, { timeZone: "UTC", ...options }).formatToParts(at);
  const part = (options, at, type) => parts(options, at).find((one) => one.type === type).value;
  const alone = (options, at) => new Intl.DateTimeFormat(code, { timeZone: "UTC", ...options }).format(at);
  // The pattern of each month, with the numbers and the weekday left open.
  const patterns = (options) =>
    range(12).map((month) =>
      parts(options, date(month, 15))
        .map(({ type, value }) => ({ weekday: "{E}", day: "{d}", year: "{y}" })[type] ?? value)
        .join(""),
    );
  const long = { weekday: "long", month: "long", day: "numeric" };
  const short = { weekday: "short", month: "short", day: "numeric" };
  // A moment with its numbers left open: `{dd}` has two digits, `{H}` counts to 23 and `{h}` to 12.
  const moment = (options) => {
    const names = { day: "d", month: "M", year: "y", minute: "m", second: "s", dayPeriod: "a" };
    const hours = parts(options, afternoon).some(({ type }) => type === "dayPeriod") ? "h" : "H";
    return parts(options, morning)
      .map(({ type, value }) => {
        const name = type === "hour" ? hours : names[type];
        if (!name) return value;
        return `{${[...value].length === 2 && name !== "a" ? name.repeat(2) : name}}`;
      })
      .join("");
  };
  const time = { timeStyle: "short" };
  const halves = parts(time, afternoon).some(({ type }) => type === "dayPeriod");
  const digits = new Intl.NumberFormat(code, { useGrouping: false }).format(1234567890);
  const locale = new Intl.Locale(code);
  return {
    first: code.startsWith("pt") ? 1 : ((locale.weekInfo ?? locale.getWeekInfo()).firstDay ?? 1),
    digits: /[0-9]/.test(part({ day: "numeric" }, date(0, 1), "day")) ? "" : digits.slice(-1) + digits.slice(0, 9),
    weekdays: weekdays.map((at) => alone({ weekday: "short" }, at)),
    months: range(12).map((month) => alone({ month: "short" }, date(month, 1))),
    month_year: patterns({ month: "long", year: "numeric" }),
    long_weekdays: weekdays.map((at) => part(long, at, "weekday")),
    long: patterns(long),
    short_weekdays: weekdays.map((at) => part(short, at, "weekday")),
    short: patterns(short),
    halves: halves ? [morning, afternoon].map((at) => part(time, at, "dayPeriod")) : [],
    clock: moment(time),
    stamp: moment({ dateStyle: "short", timeStyle: "short" }),
    moment: moment({ dateStyle: "short", timeStyle: "medium" }),
  };
}

const lines = codes.sort().map((code) => `  ${JSON.stringify(code)}: ${JSON.stringify(language(code))}`);
writeFileSync(new URL("../src/calendar_dates.json", here), `{\n${lines.join(",\n")}\n}\n`);
