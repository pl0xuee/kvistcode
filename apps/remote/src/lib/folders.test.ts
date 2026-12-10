import { describe, expect, it, vi } from "vitest";
import type { Backend } from "./api";
import type { Agent, ConfigOption } from "./types";

const request = vi.fn();
vi.mock("./controller", () => ({
  activeBackend: () => ({ kind: "http", request }) as unknown as Backend,
  handleAuthError: () => false,
}));
vi.mock("./router", () => ({ navigate: vi.fn() }));

const { createFolder, crumbs, joinPath, listFolder, parentPath, recentFolders, trimSlash } = await import("./folders");
const { mockFolders } = await import("../mock/folders");
const { modeFirst } = await import("../screens/AgentControls");

describe("folder requests", () => {
  it("asks for the home folder by default, and passes the path and hidden folders", async () => {
    request.mockResolvedValue({ path: "/home/me", parent: "/home", home: "/home/me", exists: true, entries: [] });
    await listFolder();
    expect(request).toHaveBeenLastCalledWith("GET", "/api/folders");
    await listFolder("/srv/my data", true);
    expect(request).toHaveBeenLastCalledWith("GET", "/api/folders?path=%2Fsrv%2Fmy+data&hidden=1");
    await createFolder("/srv/new");
    expect(request).toHaveBeenLastCalledWith("POST", "/api/folders", { path: "/srv/new" });
  });
});

const agent = (id: string, projectPath: string | undefined, lastActivityAt: number) =>
  ({ id, projectPath, lastActivityAt, createdAt: 0 }) as unknown as Agent;

describe("recentFolders", () => {
  it("lists each agent folder once, most recent first, capped", () => {
    const agents = [
      agent("a", "/home/me/old", 1),
      agent("b", "/home/me/web/", 30),
      agent("c", "/home/me/web", 20),
      agent("d", undefined, 99), // a share link's agent has no folder
      agent("e", "/home/me/api", 25),
    ];
    expect(recentFolders(agents)).toEqual(["/home/me/web", "/home/me/api", "/home/me/old"]);
    expect(recentFolders(agents, 2)).toEqual(["/home/me/web", "/home/me/api"]);
    expect(recentFolders([])).toEqual([]);
  });
});

describe("paths", () => {
  it("trims trailing separators but keeps a root", () => {
    expect(trimSlash("/home/me/")).toBe("/home/me");
    expect(trimSlash("/")).toBe("/");
    expect(trimSlash("C:\\Users\\me\\")).toBe("C:\\Users\\me");
    expect(trimSlash("C:\\")).toBe("C:\\");
  });

  it("finds the parent, up to the root", () => {
    expect(parentPath("/home/me/code")).toBe("/home/me");
    expect(parentPath("/home")).toBe("/");
    expect(parentPath("/")).toBeNull();
    expect(parentPath("C:\\Users\\me")).toBe("C:\\Users");
    expect(parentPath("C:\\Users")).toBe("C:\\");
    expect(parentPath("C:\\")).toBeNull();
    expect(parentPath("relative")).toBeNull();
  });

  it("joins with the separator the folder uses", () => {
    expect(joinPath("/home/me", "code")).toBe("/home/me/code");
    expect(joinPath("/home/me/", "code")).toBe("/home/me/code");
    expect(joinPath("/", "srv")).toBe("/srv");
    expect(joinPath("C:\\Users", "me")).toBe("C:\\Users\\me");
  });

  it("builds breadcrumbs from Home when inside it, else from the root", () => {
    expect(crumbs("/home/me/code/web", "/home/me")).toEqual([
      { name: "Home", path: "/home/me" },
      { name: "code", path: "/home/me/code" },
      { name: "web", path: "/home/me/code/web" },
    ]);
    expect(crumbs("/srv/data", "/home/me")).toEqual([
      { name: "/", path: "/" },
      { name: "srv", path: "/srv" },
      { name: "data", path: "/srv/data" },
    ]);
    expect(crumbs("/", null)).toEqual([{ name: "/", path: "/" }]);
  });
});

describe("mock folder tree", () => {
  it("lists folders, hides dot folders, and creates missing ones", () => {
    const home = mockFolders("GET", "", null);
    expect(home.path).toBe("/home/dev");
    expect(home.entries.map((e) => e.name)).toEqual(["code", "Documents", "locked"]);
    expect(mockFolders("GET", "path=~&hidden=1", null).entries.map((e) => e.name)).toContain(".config");
    const code = mockFolders("GET", `path=${encodeURIComponent("/home/dev/code")}`, null);
    expect(code.entries.find((e) => e.name === "acme-web")?.isGitRepo).toBe(true);
    const missing = mockFolders("GET", `path=${encodeURIComponent("/home/dev/new/thing")}`, null);
    expect(missing).toMatchObject({ exists: false, parent: "/home/dev/new" });
    expect(mockFolders("POST", "", { path: "/home/dev/new/thing" }).exists).toBe(true);
    expect(mockFolders("GET", "path=%2Fhome%2Fdev%2Fnew", null).entries.map((e) => e.name)).toEqual(["thing"]);
    expect(() => mockFolders("POST", "", { path: "relative" })).toThrow();
  });
});

describe("composer settings order", () => {
  const opt = (id: string, category: string | null) => ({ id, name: id, category, currentValue: "", options: [] }) as ConfigOption;
  it("puts how the agent may act first, like the desktop app", () => {
    const out = modeFirst([opt("model", "model"), opt("effort", "thought_level"), opt("mode", "mode")]);
    expect(out.map((o) => o.id)).toEqual(["mode", "model", "effort"]);
    expect(modeFirst([opt("model", "model"), opt("x", null)]).map((o) => o.id)).toEqual(["model", "x"]);
  });
});
