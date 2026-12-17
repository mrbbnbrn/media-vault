// A screen that shows the recovery words keeps the window out of screenshots,
// recordings and screen sharing while it is open, also when "Hide this window
// from screenshots and screen sharing" is off in Settings.

import { useEffect } from 'react';
import { api } from './api';

export function useHiddenFromCapture() {
  useEffect(() => {
    void api.captureHold(true);
    return () => void api.captureHold(false);
  }, []);
}
