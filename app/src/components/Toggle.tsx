/** One switch in Settings: its name, a short explanation (always), and the switch. A click on the words switches it too. */
export function Toggle({ title, desc, on, set, disabled }: { title: string; desc: string; on: boolean; set: (v: boolean) => void; disabled?: boolean }) {
  return (
    <div className={`setting${disabled ? ' off' : ''}`}>
      <div className="text switches" onClick={() => !disabled && set(!on)}>
        <span className="title">{title}</span>
        <span className="desc">{desc}</span>
      </div>
      <button type="button" role="switch" aria-checked={on} aria-label={title} className="toggle" disabled={disabled} onClick={() => set(!on)} />
    </div>
  );
}
