import { useState } from "react";
import { readAppearance, setAppearance, type Appearance } from "@/lib/appearance";
import { Segmented } from "./Segmented";

const OPTIONS: readonly { value: Appearance; label: string }[] = [
  { value: "system", label: "System" },
  { value: "dark", label: "Dark" },
  { value: "light", label: "Light" },
];

/** Light or dark, for this device only. */
export function AppearanceRow() {
  const [value, setValue] = useState(readAppearance);
  return (
    <div className="py-3">
      <p id="appearance-label" className="text-[14px] text-muted">
        Appearance
      </p>
      <Segmented
        labelId="appearance-label"
        options={OPTIONS}
        value={value}
        onChange={(v) => {
          setValue(v);
          setAppearance(v);
        }}
      />
    </div>
  );
}
