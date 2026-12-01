import { sfx } from "./Sfx.js";

/**
 * The corner volume control (index.html's #audio): a mute button and a slider, over the menu and the game
 * alike. M mutes, - and = turn it down and up; none of it needs the mouse, so pointer lock is never touched.
 */
export function initAudioControl() {
  const root = document.getElementById("audio");
  const btn = document.getElementById("audio-mute") as HTMLButtonElement | null;
  const slider = document.getElementById("audio-vol") as HTMLInputElement | null;
  if (!root || !btn || !slider) return;
  const sync = () => {
    const off = sfx.muted || sfx.volume === 0;
    root.classList.toggle("off", off);
    btn.setAttribute("aria-pressed", String(off));
    btn.title = off ? "Unmute (M)" : "Mute (M)";
    slider.value = String(Math.round(sfx.muted ? 0 : sfx.volume * 100));
    slider.style.setProperty("--fill", `${slider.value}%`);
    slider.setAttribute("aria-valuetext", off ? "muted" : `${slider.value}%`);
  };
  sfx.onChange(sync);
  sync();
  btn.addEventListener("click", () => { sfx.unlock(); sfx.toggleMute(); btn.blur(); });
  slider.addEventListener("input", () => { sfx.unlock(); sfx.setVolume(Number(slider.value) / 100); });
  slider.addEventListener("change", () => slider.blur()); // arrows/WASD go back to the game
  // the game never sees clicks on the control
  root.addEventListener("pointerdown", (e) => e.stopPropagation());
  addEventListener("keydown", (e) => {
    if (e.repeat && e.code === "KeyM") return;
    const t = e.target as HTMLElement | null;
    if (t && (t.tagName === "INPUT" && (t as HTMLInputElement).type === "text" || t.isContentEditable)) return;
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    if (e.code === "KeyM") sfx.toggleMute();
    else if (e.code === "Minus" || e.code === "NumpadSubtract") sfx.setVolume((sfx.muted ? 0 : sfx.volume) - 0.1);
    else if (e.code === "Equal" || e.code === "NumpadAdd") sfx.setVolume((sfx.muted ? 0 : sfx.volume) + 0.1);
  });
}
