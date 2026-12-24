/** A small on-off choice among a few that wrap onto more lines. */
export function Pill({ pressed, onClick, children }: { pressed: boolean; onClick: () => void; children: React.ReactNode }) {
  return (
    <button
      type="button"
      aria-pressed={pressed}
      onClick={onClick}
      className={`h-6 rounded-pill px-2.5 text-[0.6875rem] font-medium outline-none transition-colors focus-visible:ring-2 focus-visible:ring-focus ${
        pressed ? "bg-action-bg text-action-fg" : "bg-surface-raised text-text-secondary hover:text-text-primary"
      }`}
    >
      {children}
    </button>
  );
}
