import { useEffect, useRef } from "react";
import { useUi } from "@/store/ui";
import { useGithubDeviceLogin } from "./GithubDeviceLogin";

/**
 * Calls `then` when a GitHub sign-in may have finished: the sign-in terminal closed, or (in the
 * served desktop UI) the device-code dialog closed.
 */
export function useAfterGithubSignIn(then: () => void) {
  const terminal = useUi((s) => s.terminal);
  const hadTerminal = useRef(false);
  useEffect(() => {
    if (terminal) hadTerminal.current = true;
    else if (hadTerminal.current) {
      hadTerminal.current = false;
      then();
    }
  }, [terminal, then]);
  const deviceLogin = useGithubDeviceLogin((s) => s.open);
  const hadDeviceLogin = useRef(false);
  useEffect(() => {
    if (deviceLogin) hadDeviceLogin.current = true;
    else if (hadDeviceLogin.current) {
      hadDeviceLogin.current = false;
      then();
    }
  }, [deviceLogin, then]);
}
