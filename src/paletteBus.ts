export const PALETTE_EVENT = "noctbeat:palette";

export function openPalette() {
  window.dispatchEvent(new CustomEvent(PALETTE_EVENT));
}
