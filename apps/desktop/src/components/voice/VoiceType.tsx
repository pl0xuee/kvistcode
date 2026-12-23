import { ArrowUp } from "lucide-react";
import { useState } from "react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { sayToVoiceAssistant } from "@/store/voiceAssistant";

const MAX_TYPED = 4000;

/** Type to the assistant instead of talking; with no session running this starts one. */
export function VoiceType({ live }: { live: boolean }) {
  const [text, setText] = useState("");
  const [sending, setSending] = useState(false);
  const send = async () => {
    const words = text.trim();
    if (!words || sending) return;
    setSending(true);
    setText("");
    // Not taken: what was typed comes back, unless something new was typed meanwhile.
    if (!(await sayToVoiceAssistant(words))) setText((t) => t || words);
    setSending(false);
  };
  return (
    <form
      data-va-type
      className="flex items-center gap-1.5 border-t border-line px-3 py-2.5"
      onSubmit={(e) => {
        e.preventDefault();
        void send();
      }}
    >
      <Input
        value={text}
        maxLength={MAX_TYPED}
        aria-label="Type to the voice assistant"
        placeholder={live ? "Type instead…" : "Type to start again…"}
        className="h-8 min-w-0 flex-1"
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          if (e.key !== "Escape" || e.nativeEvent.isComposing) return;
          // Leaves the field; the next Esc is the panel's again.
          e.preventDefault();
          e.stopPropagation();
          e.currentTarget.blur();
        }}
      />
      <Button type="submit" variant="ghost" size="icon-sm" aria-label="Send" disabled={!text.trim() || sending}>
        <ArrowUp />
      </Button>
    </form>
  );
}
