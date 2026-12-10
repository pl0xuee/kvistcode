// Where this UI runs, decided once at startup:
//   tauri   the desktop app's window (commands over Tauri IPC)
//   server  served by kvistcode-server at /desktop/ (commands over HTTP, built with `npm run build:web`)
//   mock    a plain browser in dev, tests and screenshots (the in-memory backend in ./mock.ts)

export type Host = "tauri" | "server" | "mock";

/** Which web app the headless server's `/` opens: "desktop" or "phone" (unset: by screen width). */
export const WEB_UI_KEY = "kvistcode.webUi";

export function detectHost(): Host {
  if (typeof window !== "undefined" && "__TAURI_INTERNALS__" in window) return "tauri";
  if (import.meta.env.VITE_KVISTCODE_HOST === "server") return "server";
  return "mock";
}

export const host: Host = detectHost();

export const isServerHost = () => host === "server";

/** Server host: open the phone layout instead, and remember it for `/`. */
export function openPhoneView() {
  try {
    localStorage.setItem(WEB_UI_KEY, "phone");
  } catch {
    // Not remembered; `/?ui=phone` still opens it this time.
  }
  location.assign("/?ui=phone");
}
