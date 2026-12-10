/// <reference types="vite/client" />

interface ImportMetaEnv {
  /** "1" bundles the browser mock backend into a production build (UI review only). */
  readonly VITE_KVISTCODE_MOCK?: string;
  /** "server" in `npm run build:web` (the UI kvistcode-server serves at /desktop/). Set by vite.config.ts. */
  readonly VITE_KVISTCODE_HOST?: string;
}
