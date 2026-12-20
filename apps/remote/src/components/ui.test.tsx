import { describe, expect, it } from "vitest";
import { renderToString } from "@/test/render";
import { breakAfterSlashes } from "./ui";

describe("breakAfterSlashes", () => {
  it("lets a path wrap after each folder", () => {
    expect(renderToString(<p>{breakAfterSlashes("Edit src/billing/CheckoutButton.tsx")}</p>)).toBe("<p>Edit src/<wbr></wbr>billing/<wbr></wbr>CheckoutButton.tsx</p>");
  });

  it("leaves text without a slash alone", () => {
    expect(breakAfterSlashes("Run npm test")).toBe("Run npm test");
  });
});
