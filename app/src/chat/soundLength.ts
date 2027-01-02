/** How long a recording lasts, as far as the player can tell. */
export type SoundLength = { playable: true; seconds: number | null } | { playable: false };

/** A player that says nothing for this long is not waited for: the message could not be sent meanwhile. */
const ANSWER_MS = 10_000;

/** Asks the web view's own player, so what it accepts here is what plays in the message. */
export function soundLength(recording: Blob): Promise<SoundLength> {
  const address = URL.createObjectURL(recording);
  const player = new Audio();
  player.preload = "metadata";
  let silent: ReturnType<typeof setTimeout>;
  return new Promise<SoundLength>((resolve) => {
    player.onerror = () => resolve({ playable: false });
    // Infinity or 0 is a player that does not know: a recording the browser made itself, or an Ogg file on Linux.
    player.onloadedmetadata = () =>
      resolve({ playable: true, seconds: player.duration > 0 && Number.isFinite(player.duration) ? player.duration : null });
    silent = setTimeout(() => resolve({ playable: true, seconds: null }), ANSWER_MS);
    player.src = address;
  }).finally(() => {
    clearTimeout(silent);
    player.onerror = null;
    player.removeAttribute("src");
    URL.revokeObjectURL(address);
  });
}
