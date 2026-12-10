import { describe, expect, it } from "vitest";
import { DEVICE_URL, deviceUrl, followDeviceLogin, type DeviceLogin } from "./githubLogin";

const state = (s: DeviceLogin["state"], extra: Partial<DeviceLogin> = {}): DeviceLogin => ({
  state: s,
  code: null,
  url: null,
  error: null,
  ...extra,
});

describe("the server's GitHub sign-in", () => {
  it("opens only github.com pages for the code", () => {
    expect(deviceUrl("https://github.com/login/device")).toBe(DEVICE_URL);
    expect(deviceUrl("https://github.com/login/device?x=1")).toBe("https://github.com/login/device?x=1");
    expect(deviceUrl(null)).toBe(DEVICE_URL);
    expect(deviceUrl("http://github.com/login/device")).toBe(DEVICE_URL);
    expect(deviceUrl("https://github.com.evil.example/login")).toBe(DEVICE_URL);
    expect(deviceUrl("javascript:alert(1)")).toBe(DEVICE_URL);
    expect(deviceUrl("not a url")).toBe(DEVICE_URL);
  });

  it("starts, shows the code, and waits until gh is done", async () => {
    const answers = [
      state("waiting", { code: "AB12-CD34", url: DEVICE_URL }),
      state("waiting", { code: "AB12-CD34", url: DEVICE_URL }),
      state("done"),
    ];
    const calls: string[] = [];
    const seen: DeviceLogin[] = [];
    const end = await followDeviceLogin(
      (s) => seen.push(s),
      () => false,
      async (command) => {
        calls.push(command);
        return answers.shift()!;
      },
    );
    expect(end.state).toBe("done");
    expect(calls).toEqual(["github_login", "github_login_wait", "github_login_wait"]);
    expect(seen[0].code).toBe("AB12-CD34");
    expect(seen.map((s) => s.state)).toEqual(["waiting", "waiting", "done"]);
  });

  it("stops following once told to", async () => {
    let stop = false;
    const calls: string[] = [];
    const end = await followDeviceLogin(
      () => {},
      () => stop,
      async (command) => {
        calls.push(command);
        if (command === "github_login_wait") stop = true;
        return state("waiting", { code: "AB12-CD34" });
      },
    );
    expect(end.state).toBe("waiting");
    expect(calls).toEqual(["github_login", "github_login_wait"]);
  });

  it("passes a failure straight through", async () => {
    const end = await followDeviceLogin(
      () => {},
      () => false,
      async () => state("failed", { error: "access_denied" }),
    );
    expect(end).toEqual(state("failed", { error: "access_denied" }));
  });
});
