// Every keyboard and mouse shortcut in one list (the ? button, or the ? key).

import { useEffect } from 'react';
import { useViewerPrefs } from '../prefs';
import { Modal } from './Dialogs';
import { noLayerOpen } from '../keylayers';
import { panicKeyNow } from '../panickey';

export const shortcuts = (seek: number, big: number): { group: string; keys: [string, string][] }[] => [
  {
    group: 'Library',
    keys: [
      ['Ctrl+Z', 'Undo the last change (move, delete, tag, favourite…)'],
      ['Ctrl+Y / Ctrl+Shift+Z', 'Do again what you just undid (it says so when something can’t be done again)'],
      ['Ctrl+S', 'Save now (changes are also saved by themselves right away)'],
      ['Double-click', 'Open'],
      ['Ctrl / Shift + click', 'Select several'],
      ['Ctrl+A', 'Select everything shown (Esc clears)'],
      ['Click', 'Select (a folder in the sidebar also opens)'],
      ['Arrow keys', 'Move the selection (Shift: extend it)'],
      ['Enter', 'Open the selected item or folder'],
      ['In Quick sort', 'Type a folder name and press Enter; Enter alone: the same folder again; Ctrl+1 … Ctrl+9: the folder with that number'],
      ['Space', 'Quick look (Space or Esc closes, ←/→ next and previous, F favourite, T tags, Delete to the trash, Ctrl+Z undo, Ctrl+Y again)'],
      ['F', 'Favourite what is selected (again: take it out)'],
      ['T', 'Tags of what is selected: click to put one on or take it off, or type (Enter takes the marked one)'],
      ['Type letters in the folder list', 'Jump to the first folder starting with them (click the list first)'],
      ['Backspace / Alt+←', 'Back (also the mouse back button)'],
      ['Alt+→', 'Forward (also the mouse forward button)'],
      ['Several words in the search', 'All of them must be in the name, in any order; "words in quotes" stay together'],
      ['Ctrl+F', 'Search; in a folder only inside it and its subfolders (× on “in …” searches everywhere; Esc clears, Esc again leaves the search)'],
      ['Middle-click a folder', 'Open it in a new tab (in the background)'],
      ['Shift + middle-click a folder', 'Play it as a slideshow'],
      ['Folders and items together', 'Select both (Ctrl + click); the bar at the bottom acts on all of them — favourite, tag, play… apply to everything inside the folders'],
      ['Ctrl + mouse wheel', 'More or fewer items per row'],
      ['Hold Alt + point at a picture', 'Enlarge it in place, whole and at full resolution (videos play)'],
      ['Ctrl+X / Ctrl+C, then Ctrl+V', 'Move or copy items and folders into another folder (Ctrl+V on the desktop copies them out, after asking)'],
      ['Ctrl+V (picture or files copied elsewhere)', 'Imports them into the open folder'],
      ['Drag onto a folder’s top or bottom edge', 'Put folders in your own order'],
      ['Drag in empty space', 'Select everything in the box'],
      ['Ctrl + plus / minus, Ctrl+0 or Ctrl+*', 'Bigger or smaller interface; reset'],
      ['F2', 'Rename what is selected (several at once: numbered, find and replace, add text, or one by one)'],
      ['Delete', 'Move what is selected to the trash (asks first for folders; Enter confirms)'],
      ['Right-click', 'Options for an item or folder (the same everywhere: grid, timeline, search, face wall, the viewer; the bar at the bottom has them too)'],
      ['Choose the folder sort again', 'Sort again now (folders keep their places while background work changes their numbers)'],
      ['Right-click › Find similar', 'Pictures that look like this one'],
      ['Drag onto a folder', 'Move items or folders there (also onto “Not in a folder” or the folder path)'],
      ['?', 'This list'],
      ['Ctrl+Shift+Alt+T (anywhere)', 'Timing panel: how long things take on this PC (Copy report to send it)'],
    ],
  },
  {
    group: 'Everywhere',
    keys: [
      ['Esc', 'Closes what is on top: a menu, a dialog, the viewer, the museum… (in the library: clears the selection)'],
      ['Backspace / Alt+← / mouse back button', 'Back: leaves what is on top, else the folder or view before'],
      ['Alt+→ / mouse forward button', 'Forward (library)'],
      ['↑ / ↓ in a menu', 'Move through it (→ opens a submenu, Enter chooses)'],
    ],
  },
  {
    group: 'Tabs',
    keys: [
      ['Ctrl+T', 'New tab'],
      ['Ctrl+W', 'Close the tab (also middle-click it, or its ×)'],
      ['Ctrl+Shift+T', 'Reopen the last closed tab'],
      ['Ctrl+Tab / Ctrl+Shift+Tab', 'Next / previous tab (also Ctrl+PgDn / Ctrl+PgUp)'],
      ['Ctrl+1 … Ctrl+8', 'Go to that tab (Ctrl+9: the last one)'],
      ['Drag a tab', 'Put it somewhere else'],
      ['Right-click a tab', 'Duplicate, close others, close to the right…'],
      ['Double-click the title bar', 'Maximise or restore the window'],
    ],
  },
  {
    group: 'Viewer — all media',
    keys: [
      ['Esc / Backspace / Alt+←', 'Back to where you were in the library (also the mouse back button); Esc resets the zoom and leaves full screen first'],
      ['Mouse wheel', 'Next / previous item (scrolls inside text and PDF)'],
      ['Ctrl + wheel', 'Zoom at the mouse'],
      ['Double-click', 'Zoom in 2× at the mouse; again: as it fits (multi-screen: watch that window alone)'],
      ['Drag', 'Draw a rectangle — click inside to zoom to it. Zoomed in: move around (Shift + drag draws the rectangle)'],
      ['Drag sideways beside the picture', 'Previous / next item (also in the wide strips at the far left and right; a short drag springs back)'],
      ['Click at the far left / right', 'Previous / next item (an arrow shows there)'],
      ['Right-drag', 'Move around when zoomed, too'],
      ['1', 'Real size: 100 % of the picture’s own pixels'],
      ['0', 'Reset zoom (as it fits)'],
      ['+  /  −', 'Zoom in / out'],
      ['P', 'Crisp pixels when zoomed in (no smoothing) on/off'],
      ['R  /  Shift + R', 'Rotate right / left 90° (pictures: in the picture editor; GIFs and videos: only how it shows until Save rotation, Ctrl+Z undoes that)'],
      ['Space', 'Slideshow on/off (videos: play/pause)'],
      ['M', 'Mini player: keep watching in a corner while you browse'],
      ['Shift + M', 'Mute'],
      ['F', 'Favourite on/off'],
      ['T', 'Tags: click to put one on or take it off, or type'],
      ['F11', 'Clean full screen'],
      ['Right-click', 'Edit or rotate, faces, favourite, tags, move, rename, share… (the library’s item options)'],
      ['Delete', 'Move it to the trash and go on to the next one'],
      ['Ctrl+Z', 'Undo the last change (favourite, how often it comes up, delete, tags, rotation…); a deleted item comes back. Ctrl+Y does it again'],
      ['I', 'Info: size, dates, folder; favourite, tags and note can be changed there (←/→ in the empty tag box: previous and next)'],
    ],
  },
  {
    group: 'Pictures',
    keys: [
      ['← / →', 'Previous / next item'],
      ['E', 'Edit: crop, straighten, rotate, flip, light and colour; saved as a copy next to the original (Esc cancels)'],
      ['U', 'Upscale ×4 with AI, offline (again: back to the normal picture; while it works: stop)'],
      ['Hold O', 'Show the original while looking at the upscaled picture'],
    ],
  },
  {
    group: 'Text and PDF',
    keys: [
      ['Space / Page Down', 'On by a screenful (Shift + Space or Page Up: back)'],
      ['↑ / ↓, Home / End', 'A little up or down, the start, the end'],
      ['Page number at the top left', 'Type a page and press Enter to go there; a PDF opens at the page you were on'],
    ],
  },
  {
    group: 'Videos and GIFs',
    keys: [
      ['← / →', `Jump back / forward ${seek} s (change in Settings); at the end → goes to the next item, at the start ← to the previous`],
      ['Shift + ← / →', `Jump back / forward ${big} s (change in Settings)`],
      ['Ctrl + ← / →', 'One frame back / forward (pauses)'],
      ['Ctrl + Space', 'Next item'],
      ['Shift + Space', 'Previous item'],
      ['↑ / ↓', 'Louder / softer (videos and music)'],
      ['[  /  ]', 'Slower / faster, 0.25× to 3× (on a Turkish keyboard also Ğ and Ü)'],
      ['A  /  B', 'Set loop start / end'],
      ['X', 'Clear the loop'],
      ['K', 'Add a bookmark here'],
      ['S', 'Save this frame as a picture'],
      ['MP4 button', 'Save the A–B part of a video as an MP4 with its sound, next to it'],
      ['Right-click › Find the best frames…', 'Looks through the video for its sharpest, best-lit moments; tick the ones to save as pictures'],
      ['Hover the position bar', 'See the time (and a small frame) there'],
    ],
  },
  {
    group: 'Discovery river',
    keys: [
      ['Point at a picture', 'It slows, comes closer and shows its name (videos play, muted)'],
      ['Click', 'Open it in the viewer (closing the viewer carries on where the river was)'],
      ['Hold and move', 'Carry a picture around; let go while moving to flick it (it keeps your speed)'],
      ['Right-click while holding', 'Freeze it right there (grab it again to let it go)'],
      ['Middle-click', 'Open it in the mini player'],
      ['F', 'Favourite the picture you point at'],
      ['Mouse wheel  /  ← →', 'Slower or faster current'],
      ['Mouse at the bottom', 'Speed, flow amount and layers'],
      ['Space', 'Pause / carry on'],
      ['F11', 'Clean full screen (in the museum too)'],
      ['Esc', 'Leave full screen, then the river'],
    ],
  },
  {
    group: 'Multi-screen',
    keys: [
      ['Space', 'Pause / play all (while you watch one alone: only that one)'],
      ['1 – 8', 'Choose a panel'],
      ['← / →, M, F', 'Previous / next, mute and favourite in the chosen panel'],
      ['Ctrl+Z  /  Ctrl+Y', 'Undo the last change (a favourite, a deleted layout…) / do it again'],
      ['Double-click a panel', 'Watch it alone; the others pause. Double-click or Esc to return'],
      ['F over a wall tile', 'Favourite on/off for the one under the mouse (all six wall modes)'],
      ['Right-click a wall tile', 'Favourite, show it in its folder; lock it (Wall and Mosaic)'],
      ['Double-click a wall tile', 'Watch it alone; the wall waits'],
      ['F11', 'Clean full screen'],
    ],
  },
  {
    group: 'Anywhere',
    keys: [[panicKeyNow(), 'Lock the vault now (panic key; a vault without a password just closes)']],
  },
];

export function ShortcutsDialog({ onClose }: { onClose: () => void }) {
  const p = useViewerPrefs();
  return (
    <Modal title="Keyboard and mouse shortcuts" onClose={onClose} wide>
      <div className="shortcuts">
        {shortcuts(p.seekSeconds, p.seekBigSeconds).map((g) => (
          <section key={g.group}>
            <h3>{g.group}</h3>
            <dl>
              {g.keys.map(([k, what]) => (
                <div key={k + what}>
                  <dt><kbd>{k}</kbd></dt>
                  <dd>{what}</dd>
                </div>
              ))}
            </dl>
          </section>
        ))}
      </div>
      <div className="row" style={{ justifyContent: 'flex-end' }}>
        <button type="button" className="btn btn-primary" onClick={onClose}>Close</button>
      </div>
    </Modal>
  );
}

/** Opens the list when ? is pressed (outside text fields). */
export function useHelpKey(open: () => void) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== '?' || !noLayerOpen() || (e.target as HTMLElement).closest('input, textarea, select, [role=dialog]')) return;
      e.preventDefault();
      open();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open]);
}
