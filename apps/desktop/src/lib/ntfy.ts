/** What kvistcode-server sends in place of a saved secret (`commands::MASKED` in kvistcode-remote). */
export const MASKED = "•".repeat(8);

/**
 * Whether the ntfy topic field holds something usable: empty (pushes off), a full http(s)
 * URL, or the saved URL as the server shows it to a browser (masked). The server takes the
 * masked value back as "the saved one", for saving and for a test push.
 */
export function ntfyUrlValid(value: string): boolean {
  const v = value.trim();
  return v === "" || v === MASKED || /^https?:\/\/\S+$/i.test(v);
}
