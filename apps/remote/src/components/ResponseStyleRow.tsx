import { setResponseStyle } from "@/lib/phoneActions";
import { RESPONSE_STYLES } from "@/lib/responseStyle";
import { useStore } from "@/lib/store";
import { Segmented } from "./Segmented";

/**
 * "How agents report" in the phone's settings: concise, balanced or detailed. The same setting as on the computer;
 * it shapes how agents write their replies (new agents, and existing ones the next time their session resumes).
 * Hidden when the server doesn't send it (an older Kvistcode, or a read-only link).
 */
export function ResponseStyleRow() {
  const style = useStore((s) => s.responseStyle);
  if (!style) return null;
  const current = RESPONSE_STYLES.find((o) => o.value === style);
  return (
    <div className="py-3">
      <p id="response-style-label" className="text-[14px] text-muted">
        How agents report
      </p>
      <Segmented labelId="response-style-label" options={RESPONSE_STYLES} value={style} onChange={(v) => void setResponseStyle(v)} />
      <p className="mt-2 text-[12.5px] leading-snug text-steel">{current?.description}</p>
    </div>
  );
}
