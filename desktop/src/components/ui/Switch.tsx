import { cn } from "@/lib/utils";

interface SwitchProps {
  checked: boolean;
  onCheckedChange: (next: boolean) => void;
  disabled?: boolean;
  id?: string;
  ariaLabel?: string;
}

export function Switch({ checked, onCheckedChange, disabled, id, ariaLabel }: SwitchProps) {
  return (
    <button
      id={id}
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={ariaLabel}
      disabled={disabled}
      onClick={() => onCheckedChange(!checked)}
      className={cn(
        "relative inline-flex h-[24px] w-[42px] shrink-0 items-center rounded-full border transition-colors duration-200",
        "ease-[cubic-bezier(0.22,1,0.36,1)] disabled:opacity-45",
        checked
          ? "border-[var(--emerald-border)] bg-[var(--emerald-bg)]"
          : "border-[var(--hairline)] bg-[var(--surface-high)]"
      )}
    >
      <span
        className={cn(
          "pointer-events-none block h-[18px] w-[18px] rounded-full shadow-sm transition-transform duration-200",
          "ease-[cubic-bezier(0.22,1,0.36,1)]",
          checked
            ? "translate-x-[20px] bg-[var(--emerald)]"
            : "translate-x-[2px] bg-[var(--on-surface-muted)]"
        )}
      />
    </button>
  );
}
