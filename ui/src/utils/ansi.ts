// Lightweight ANSI escape code stripper & timestamp helper for 60fps log rendering

// Matches multi-byte CSI (\x1b[...), OSC (\x1b]...BEL/ST), VT100 charset (\x1b(B),
// and 2-byte ESC sequences (explicitly excluding '[' and ']' from the 2-byte branch).
const ANSI_PATTERN =
  // eslint-disable-next-line no-control-regex
  /\x1B(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1B]*(?:\x07|\x1B\\)|[()#%*+][ -~]|[@-Z\\^_])/g;

// Control characters excluding tab (\t)
// eslint-disable-next-line no-control-regex
const CTRL_PATTERN = /[\x00-\x08\x0B-\x1F\x7F]/g;

export function stripAnsi(input: string): string {
  if (!input) return "";
  // Fast path: skip regex if there is no ESC or control char
  let hasControl = false;
  for (let i = 0; i < input.length; i++) {
    const code = input.charCodeAt(i);
    if (code < 32 && code !== 9) {
      hasControl = true;
      break;
    }
    if (code === 127) {
      hasControl = true;
      break;
    }
  }
  if (!hasControl) return input;
  return input.replace(ANSI_PATTERN, "").replace(CTRL_PATTERN, "");
}

export function formatLogTime(timestampMs: number): string {
  const date = new Date(timestampMs);
  const h = String(date.getHours()).padStart(2, "0");
  const m = String(date.getMinutes()).padStart(2, "0");
  const s = String(date.getSeconds()).padStart(2, "0");
  return `${h}:${m}:${s}`;
}
