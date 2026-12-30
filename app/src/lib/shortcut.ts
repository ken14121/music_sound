const NAMED: Record<string, string> = {
  Space: "Space",
  PageUp: "PageUp",
  PageDown: "PageDown",
  End: "End",
  Home: "Home",
  ArrowLeft: "Left",
  ArrowUp: "Up",
  ArrowRight: "Right",
  ArrowDown: "Down",
  Insert: "Insert",
  Delete: "Delete",
  NumpadMultiply: "NumMultiply",
  NumpadAdd: "NumAdd",
  NumpadSubtract: "NumSubtract",
  NumpadDecimal: "NumDecimal",
  NumpadDivide: "NumDivide",
  Pause: "Pause",
  ScrollLock: "ScrollLock",
};

/** 押されたキーを「Ctrl+Alt+F9」の形にする。修飾キーだけのときは null */
export function shortcutFrom(event: KeyboardEvent): string | null {
  const { code } = event;
  const key =
    /^Key([A-Z])$/.exec(code)?.[1] ??
    /^Digit(\d)$/.exec(code)?.[1] ??
    /^(F\d+)$/.exec(code)?.[1] ??
    code.replace(/^Numpad(\d)$/, "Num$1").match(/^Num\d$/)?.[0] ??
    NAMED[code];
  if (!key) return null;
  const parts = [event.ctrlKey && "Ctrl", event.altKey && "Alt", event.shiftKey && "Shift", key];
  return parts.filter(Boolean).join("+");
}
