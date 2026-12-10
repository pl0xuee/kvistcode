import { describe, expect, it } from "vitest";
import { isOtherUrl, safeMailto, webLink, workspaceTarget } from "./paths";

describe("open_path in a browser", () => {
  const agents = [
    { id: "a", cwd: "/home/me/shop" },
    { id: "b", cwd: "/home/me/shop/.worktrees/fix" },
    { id: "c", cwd: "/srv/other/" },
  ];

  it("opens a path in the Files tab of the agent working there", () => {
    expect(workspaceTarget("/home/me/shop/src/app.ts", agents, null)).toEqual({ agentId: "a", rel: "src/app.ts" });
    expect(workspaceTarget("/home/me/shop", agents, null)).toEqual({ agentId: "a", rel: "" });
    expect(workspaceTarget("/srv/other/README.md", agents, null)).toEqual({ agentId: "c", rel: "README.md" });
    // The deepest folder wins, unless the agent on screen works there too.
    expect(workspaceTarget("/home/me/shop/.worktrees/fix/a.ts", agents, null)).toEqual({ agentId: "b", rel: "a.ts" });
    expect(workspaceTarget("/home/me/shop/.worktrees/fix/a.ts", agents, "a")).toEqual({
      agentId: "a",
      rel: ".worktrees/fix/a.ts",
    });
  });

  it("never matches a sibling folder or a climb out", () => {
    expect(workspaceTarget("/home/me/shopping/list.md", agents, null)).toBeNull();
    expect(workspaceTarget("/home/me/shop/../.ssh/id_ed25519", agents, null)).toBeNull();
    expect(workspaceTarget("/etc/passwd", agents, null)).toBeNull();
    expect(workspaceTarget("", agents, null)).toBeNull();
  });

  it("opens web and email links, keeping only a mail's safe fields", () => {
    expect(webLink("https://example.com/a?b=1")).toBe("https://example.com/a?b=1");
    expect(webLink(" http://localhost:3000 ")).toBe("http://localhost:3000/");
    expect(webLink("/home/me/x")).toBeNull();
    const mail = safeMailto("mailto:a@b.c?subject=Hi&attach=/etc/passwd&body=x") ?? "";
    expect(mail.startsWith("mailto:a@b.c?")).toBe(true);
    expect(mail).toContain("subject=Hi");
    expect(mail).toContain("body=x");
    expect(mail).not.toContain("attach");
    expect(webLink("mailto:a@b.c")).toBe("mailto:a@b.c");
  });

  it("refuses other schemes, but not a Windows drive", () => {
    for (const bad of ["file:///etc/passwd", "javascript:alert(1)", "vscode://x", "smb://host/share"]) {
      expect(webLink(bad)).toBeNull();
      expect(isOtherUrl(bad)).toBe(true);
    }
    expect(isOtherUrl("C:\\work\\a.txt")).toBe(false);
    expect(isOtherUrl("/home/me/a.txt")).toBe(false);
  });
});
