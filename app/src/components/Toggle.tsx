/** One switch in Settings: its name, a short explanation (always), and the switch. */
export function Toggle({ title, desc, on, set }: { title: string; desc: string; on: boolean; set: (v: boolean) => void }) {
  return (
    <div className="setting">
      <div className="text">
        <span className="title">{title}</span>
        <span className="desc">{desc}</span>
      </div>
      <button type="button" role="switch" aria-checked={on} aria-label={title} className="toggle" onClick={() => set(!on)} />
    </div>
  );
}
