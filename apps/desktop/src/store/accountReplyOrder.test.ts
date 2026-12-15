// A command's reply about an account can land after the stream already brought a newer check.
import { describe, expect, it } from "vitest";
import { seedAccounts } from "@/lib/mock-data";
import type { Account } from "@/lib/types";
import { useApp } from "./app";

describe("an account reply arriving late", () => {
  it("keeps the newer check and usage, and takes the rest", () => {
    const base = seedAccounts().find((a) => a.provider !== "custom")!;
    const at = (t: number, name: string): Account => ({
      ...base,
      name,
      status: base.status ? { ...base.status, checkedAt: t } : { loggedIn: true, checkedAt: t } as Account["status"],
      usage: base.usage ? { ...base.usage, updatedAt: t } : base.usage,
    });
    useApp.setState({ accounts: [] });
    useApp.getState().upsertAccount(at(200, "New"));
    useApp.getState().upsertAccount(at(100, "Renamed"));
    const got = useApp.getState().accounts.find((a) => a.id === base.id)!;
    expect(got.status?.checkedAt).toBe(200);
    if (base.usage) expect(got.usage?.updatedAt).toBe(200);
    expect(got.name).toBe("Renamed");
  });
});
