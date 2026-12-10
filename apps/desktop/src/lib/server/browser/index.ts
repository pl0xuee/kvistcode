// Commands the browser answers itself when served by kvistcode-server (notifications, sounds,
// downloads...). Each file next to this one registers its own with `browserCommand` from
// ../transport; they are all loaded here, so adding one never touches a shared list.
// Loaded by ../gate.ts, before the app starts.

import.meta.glob(["./*.ts", "!./index.ts", "!./*.test.ts"], { eager: true });
