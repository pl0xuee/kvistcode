import { isServerHost } from "./host";

/**
 * Where Kvistcode keeps secrets (API keys, webhook URLs), to follow "in" or "stored in". The
 * server has no keychain: it keeps them in a file only its own user can read.
 */
export function secretStoreLabel(server = isServerHost()): string {
  return server ? "a private file on the server (secrets.json, readable only by its user)" : "your OS keychain";
}
