import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  baseName,
  createDir,
  crumbs,
  folderNameProblem,
  joinPath,
  listDirs,
  parentPath,
  PICKED_KEY,
  pickedFolders,
  recentFolders,
  rememberPicked,
  trimSlash,
} from "./folders";
import { configureServer } from "./transport";

function memoryStorage(): Storage {
  const m = new Map<string, string>();
  return {
    get length() {
      return m.size;
    },
    clear: () => m.clear(),
    getItem: (k) => m.get(k) ?? null,
    key: (i) => [...m.keys()][i] ?? null,
    removeItem: (k) => void m.delete(k),
    setItem: (k, v) => void m.set(k, String(v)),
  };
}

let fetchMock: ReturnType<typeof vi.fn>;

beforeEach(() => {
  vi.stubGlobal("localStorage", memoryStorage());
  fetchMock = vi.fn();
  vi.stubGlobal("fetch", fetchMock);
  configureServer({ token: "tok", level: "phone", commands: { list_dirs: "phone", create_dir: "phone" } });
});

afterEach(() => {
  configureServer(null);
  vi.unstubAllGlobals();
});

describe("paths", () => {
  it("trims trailing separators but keeps roots", () => {
    expect(trimSlash("/home/sam/")).toBe("/home/sam");
    expect(trimSlash("/")).toBe("/");
    expect(trimSlash("C:\\")).toBe("C:\\");
    expect(trimSlash("C:\\Users\\sam\\")).toBe("C:\\Users\\sam");
  });

  it("joins with the separator the folder uses", () => {
    expect(joinPath("/home/sam", "app")).toBe("/home/sam/app");
    expect(joinPath("/", "tmp")).toBe("/tmp");
    expect(joinPath("C:\\Users\\sam", "app")).toBe("C:\\Users\\sam\\app");
  });

  it("goes up to the root and stops", () => {
    expect(parentPath("/home/sam")).toBe("/home");
    expect(parentPath("/home")).toBe("/");
    expect(parentPath("/")).toBeNull();
    expect(parentPath("C:\\Users")).toBe("C:\\");
  });

  it("starts the breadcrumbs at Home inside the home folder", () => {
    expect(crumbs("/home/sam/Projects/app", "/home/sam")).toEqual([
      { name: "Home", path: "/home/sam" },
      { name: "Projects", path: "/home/sam/Projects" },
      { name: "app", path: "/home/sam/Projects/app" },
    ]);
    expect(crumbs("/srv/data", "/home/sam").map((c) => c.name)).toEqual(["/", "srv", "data"]);
    expect(baseName("/home/sam/app/")).toBe("app");
  });

  it("refuses folder names the server can't make", () => {
    expect(folderNameProblem("  ")).toMatch(/name/);
    expect(folderNameProblem("a/b")).toMatch(/can't contain/);
    expect(folderNameProblem("..")).not.toBeNull();
    expect(folderNameProblem("new-app")).toBeNull();
  });
});

describe("recent folders", () => {
  it("puts picked folders first, then recent projects, then agents by activity, each once", () => {
    const agents = [
      { projectPath: "/w/old", lastActivityAt: 1, createdAt: 1 },
      { projectPath: "/w/new/", lastActivityAt: 9, createdAt: 1 },
      { projectPath: "", lastActivityAt: 5, createdAt: 1 },
    ];
    expect(recentFolders(["/p/one"], ["/r/proj", "/p/one/"], agents)).toEqual(["/p/one", "/r/proj", "/w/new", "/w/old"]);
    expect(recentFolders([], ["/a", "/b", "/c"], [], 2)).toEqual(["/a", "/b"]);
  });

  it("remembers picks most recent first and survives bad storage", () => {
    rememberPicked("/a/");
    rememberPicked("/b");
    rememberPicked("/a");
    expect(pickedFolders()).toEqual(["/a", "/b"]);
    localStorage.setItem(PICKED_KEY, "{not json");
    expect(pickedFolders()).toEqual([]);
    localStorage.setItem(PICKED_KEY, JSON.stringify(["/x", 3]));
    expect(pickedFolders()).toEqual(["/x"]);
  });
});

describe("server calls", () => {
  it("lists and creates through the web-only commands", async () => {
    const listing = { path: "/home/sam", parent: "/home", home: "/home/sam", exists: true, entries: [] };
    fetchMock.mockResolvedValue(new Response(JSON.stringify(listing), { status: 200 }));
    await expect(listDirs(undefined, true)).resolves.toEqual(listing);
    let [url, init] = fetchMock.mock.calls[0] as [string, RequestInit];
    expect(url).toBe("/api/invoke/list_dirs");
    expect(JSON.parse(init.body as string)).toEqual({ path: null, hidden: true });

    fetchMock.mockResolvedValue(new Response(JSON.stringify(listing), { status: 200 }));
    await createDir("/home/sam/new");
    [url, init] = fetchMock.mock.calls[1] as [string, RequestInit];
    expect(url).toBe("/api/invoke/create_dir");
    expect(JSON.parse(init.body as string)).toEqual({ path: "/home/sam/new" });
  });

  it("rejects with the server's message", async () => {
    fetchMock.mockResolvedValue(
      new Response(JSON.stringify({ error: "Kvistcode isn't allowed to open this folder." }), { status: 403 }),
    );
    await expect(listDirs("/root")).rejects.toBe("Kvistcode isn't allowed to open this folder.");
  });
});
