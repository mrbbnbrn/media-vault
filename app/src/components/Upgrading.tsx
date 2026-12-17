// While a vault opens: the library of an older version of the app is made smaller once, which can take some
// seconds when it holds many faces. The button then says so, with a line that nothing can go wrong.

import { useEffect, useState } from 'react';
import { onEvent } from '../api';

/** True from when the backend says it has begun until the unlocking ends (`busy` false). */
export function useUpgrading(busy: boolean): boolean {
  const [on, setOn] = useState(false);
  useEffect(() => {
    const off = onEvent('library-upgrade', () => setOn(true));
    return () => void off.then((f) => f()).catch(() => {});
  }, []);
  useEffect(() => {
    if (!busy) setOn(false);
  }, [busy]);
  return on && busy;
}

export function UpgradeNote({ on }: { on: boolean }) {
  if (!on) return null;
  return (
    <p className="faint" role="status" style={{ margin: 0, fontSize: 13, lineHeight: 1.5 }}>
      This version keeps the library in a smaller form. Changing it happens once and can take a few seconds. If it is
      interrupted, the library stays as it was.
    </p>
  );
}
