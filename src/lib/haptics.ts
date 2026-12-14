let iosSwitchLabel: HTMLLabelElement | null = null;
let lastTickAt = 0;

function reducedMotion(): boolean {
  return typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
}

function hasActivation(): boolean {
  if (typeof navigator === "undefined") return false;
  if ("userActivation" in navigator && navigator.userActivation && !navigator.userActivation.hasBeenActive) {
    return false;
  }
  return true;
}

function isAppleTouch(): boolean {
  if (typeof navigator === "undefined") return false;
  return (
    /iPhone|iPad|iPod/.test(navigator.userAgent) ||
    (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1)
  );
}

function triggerIosSwitch() {
  if (typeof document === "undefined" || !document.body) return;
  const active = document.activeElement;
  if (
    active instanceof HTMLElement &&
    active.matches("input:not([type=range],[type=checkbox],[type=radio]), textarea, select, [contenteditable]")
  ) {
    return;
  }
  if (!iosSwitchLabel) {
    const id = "filesmith-haptic-switch";
    const label = document.createElement("label");
    label.htmlFor = id;
    label.setAttribute("aria-hidden", "true");
    label.style.cssText =
      "position:fixed;top:0;left:0;width:1px;height:1px;opacity:0.001;pointer-events:none;overflow:hidden;margin:0;padding:0;";
    const input = document.createElement("input");
    input.id = id;
    input.type = "checkbox";
    input.setAttribute("switch", "");
    input.tabIndex = -1;
    input.setAttribute("aria-hidden", "true");
    input.style.cssText = "width:1px;height:1px;margin:0;padding:0;pointer-events:none;";
    label.appendChild(input);
    document.body.appendChild(label);
    iosSwitchLabel = label;
  }
  iosSwitchLabel.click();
}

function pulse(pattern: number | number[]) {
  if (reducedMotion() || !hasActivation()) return;
  if (typeof navigator.vibrate === "function") {
    try {
      navigator.vibrate(pattern);
      return;
    } catch {
      /* Fall back if blocked */
    }
  }
  if (isAppleTouch()) {
    triggerIosSwitch();
  }
}

export const haptic = {
  /** Subtle tactile tick for taps, segmented switches, selects, and toggles. */
  tap: () => pulse(14),
  /** Throttled micro-detent for slider notches while dragging. */
  tick: () => {
    const now = typeof performance !== "undefined" ? performance.now() : Date.now();
    if (now - lastTickAt < 45) return;
    lastTickAt = now;
    pulse(8);
  },
  /** Crisp detent when a slider, handle, or sheet snaps to a boundary or commits. */
  snap: () => pulse(22),
  /** Double confirmation pulse for downloads, copies, and saved presets. */
  success: () => pulse([16, 45, 22]),
  /** Distinct alert pulse for over-limit warnings and errors. */
  warning: () => pulse([28, 50, 28]),
};
