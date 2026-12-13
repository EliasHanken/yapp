import { forwardRef, useState } from "react";

interface Props {
  disabled: boolean;
  error: string | null;
  onSend: (text: string) => Promise<boolean>;
}

/// Enter sends; Shift+Enter inserts a newline; Enter while an IME is composing commits
/// the composition instead of sending.
export const Composer = forwardRef<HTMLTextAreaElement, Props>(function Composer({ disabled, error, onSend }, ref) {
  const [text, setText] = useState("");
  return (
    <div className="composer">
      <textarea
        ref={ref}
        className="composer-input"
        aria-label="Message composer"
        placeholder="Message"
        rows={1}
        value={text}
        disabled={disabled}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={async (e) => {
          if (e.key !== "Enter" || e.shiftKey || e.nativeEvent.isComposing || e.keyCode === 229) return;
          e.preventDefault();
          if (!text.trim()) return;
          if (await onSend(text)) setText("");
        }}
      />
      <div className={`composer-hint ${error ? "error" : ""}`} role={error ? "alert" : undefined}>
        {error ?? "Enter to send · Shift+Enter for a new line"}
      </div>
    </div>
  );
});
