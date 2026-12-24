import { useEffect, useRef, useState } from 'react';
import { EncryptionSection } from '../components/EncryptionSection';
import { PhoneTransferSection } from '../components/PhoneTransfer';
import { api, DEFAULT_LOOK, DEFAULT_VIEWER, onEvent, type AppConfig, type LookSettings, type ViewerSettings, type StorageDone, type StorageInfo } from '../api';
import type { Nav } from '../App';
import { Busy, ErrorBox, PasswordPair, TopBar, passwordsOk } from '../components/Chrome';
import { BackIcon, ExportIcon, WarnIcon } from '../components/Icons';
import { autoLocks, NO_PASSWORD_WARNING } from '../vaultpick';
import { CheckButtons, DamageReportView, ExportDialog, LastCheckLine } from '../components/Safety';
import { FreeSpaceSection, startStorage } from '../components/FreeSpace';
import { SecondCopySection } from '../components/SecondCopy';
import { UpscalerSection } from '../components/Upscale';
import { DepthSection } from '../components/Depth3D';
import { FaceSection } from '../components/FaceEngine';
import { PoorFaceSettingsView } from '../components/PoorFaceSettings';
import { useTasks } from '../tasks';
import { inTauri, type DataInfo, type EngineInfo, type LibraryBackup } from '../api';
import { ConfirmDialog } from '../components/Dialogs';
import { errText } from '../text';
import { ACCENTS, applyAccent, formatBytes, visibleAccent } from '../theme';
import { STYLES } from '../look';
import { GrowthSpark } from '../components/VaultGrowth';
import { LeftOutFolders } from '../components/LeftOutFolders';
import { UpdateSection } from '../components/UpdateSection';
import { setNotifyWhenDone, useJobs } from '../jobs';
import { rememberSound, setFaceBoxes, unmuteVolume, useFaceBoxes, useAppConfig, saveAppConfig } from '../prefs';
import { PanicKeyRow } from '../components/PanicKey';
import { CheckWords } from '../components/CheckWords';
import { keyText, USUAL_PANIC_KEY } from '../panickey';
import { useLayer } from '../keylayers';
import type { SettingsPage } from '../settingslink';
import { cleanSideWidth, SIDE_DEFAULT } from '../sidebarwidth';
import { setFaceScanWhen, useFaceScanWhen, type ScanWhen } from '../ml/facescan';
import { Toggle } from '../components/Toggle';
import { SettingsSearchBox, useSettingsSearch } from '../components/SettingsSearch';
import { lastPage, rememberPage, showSetting, type SettingEntry } from '../settingssearch';
import { DepthSettingsDialog, useOnRelease } from '../components/DepthSettings';
import { PREVIEWS } from './library/helpers';

type Section = SettingsPage;

/** The pages, in order. */
export const SETTINGS_PAGES: [Section, string][] = [
  ['appearance', 'Appearance'],
  ['viewer', 'Viewer'],
  ['security', 'Security'],
  ['storage', 'Storage'],
  ['space', 'Free up space'],
  ['second', 'Second copy'],
  ['phone', 'Phone transfer'],
  ['background', 'Background work'],
  ['ai', 'AI & 3D'],
  ['about', 'About'],
];

export function Settings({ nav, page, at }: { nav: Nav; page?: SettingsPage; at?: string }) {
  const [section, setSection] = useState<Section>(() => page ?? lastPage(SETTINGS_PAGES.map(([id]) => id)) ?? 'appearance');
  const goTo = (id: Section) => {
    setSection(id);
    rememberPage(id);
  };
  // Searching: what is found shows instead of the page; picking one goes there and marks it.
  const [q, setQ] = useState('');
  const [window3d, setWindow3d] = useState<SettingEntry | null>(null);
  const marking = useRef(() => {});
  useEffect(() => () => marking.current(), []);
  const search = useSettingsSearch(q, setQ, (p) => SETTINGS_PAGES.find(([id]) => id === p)?.[1] ?? '', (e: SettingEntry) => {
    setQ('');
    goTo(e.page);
    if (e.in3d) setWindow3d(e);
    marking.current();
    marking.current = showSetting(e);
  }, { password: nav.app.session?.hasPassword !== false, encrypted: nav.app.session?.encrypted !== false && !nav.app.session?.converting });
  // Opened on a page from somewhere else ("More 3D settings…" in the viewer): that page, scrolled to the part asked for.
  useEffect(() => {
    if (page) setSection(page);
    if (!at) return;
    const t = setTimeout(() => document.getElementById(at)?.scrollIntoView({ block: 'start' }), 60);
    return () => clearTimeout(t);
  }, [page, at]);
  // The shared settings (prefs.ts), not a copy: a change made elsewhere meanwhile (face boxes,
  // the mini player's sound, Pause in the jobs ring) is never written back with old values.
  const cfg: AppConfig = useAppConfig() ?? nav.app.config;
  const [error, setError] = useState<string | null>(null);
  const faceBoxesOn = useFaceBoxes();
  const refreshSoon = useRef<ReturnType<typeof setTimeout> | null>(null);

  /** Saves what differs between `next` and the settings shown (on top of the latest ones). */
  function update(next: AppConfig): Promise<void> {
    const was = cfg as unknown as Record<string, unknown>;
    const now = next as unknown as Record<string, unknown>;
    const patch: Record<string, unknown> = {};
    for (const k of Object.keys(now)) {
      if (now[k] === was[k]) continue;
      const a = was[k];
      const b = now[k];
      // One level down too (look, viewer, lock, poor faces): only the fields that changed.
      if (a && b && typeof a === 'object' && typeof b === 'object' && !Array.isArray(b)) {
        const sub: Record<string, unknown> = {};
        for (const sk of Object.keys(b)) if ((b as Record<string, unknown>)[sk] !== (a as Record<string, unknown>)[sk]) sub[sk] = (b as Record<string, unknown>)[sk];
        patch[k] = { __merge: sub };
      } else patch[k] = b;
    }
    if (!Object.keys(patch).length) return Promise.resolve();
    applyAccent(next.accent);
    return saveAppConfig((c) => {
      const out = { ...c } as unknown as Record<string, unknown>;
      for (const [k, v] of Object.entries(patch)) {
        const m = v && typeof v === 'object' && '__merge' in (v as object) ? (v as { __merge: Record<string, unknown> }).__merge : null;
        out[k] = m ? { ...((out[k] as object | undefined) ?? {}), ...m } : v;
      }
      return out as unknown as AppConfig;
    }).then(() => {
      // The rest of the app picks it up once the sliders settle (not on every step).
      if (refreshSoon.current) clearTimeout(refreshSoon.current);
      refreshSoon.current = setTimeout(() => void nav.refresh().catch(() => {}), 400);
    }, (e) => setError((e as Error).message));
  }
  const look = { ...DEFAULT_LOOK, ...(cfg.look ?? {}) };
  const setLook = (patch: Partial<LookSettings>) => update({ ...cfg, look: { ...look, ...patch } });
  const setLock = (patch: Partial<AppConfig['lock']>) => update({ ...cfg, lock: { ...cfg.lock, ...patch } });
  const viewer = { ...DEFAULT_VIEWER, ...(cfg.viewer ?? {}) };
  const setViewer = (patch: Partial<ViewerSettings>) => update({ ...cfg, viewer: { ...viewer, ...patch } });

  // (Used when you let go: the window changes its size, and the slider would slip away from under the mouse.)
  const size = useOnRelease(look.uiScale, (uiScale) => void setLook({ uiScale }));

  const custom = !ACCENTS.some((a) => a.hex === cfg.accent);
  // Esc, Backspace, Alt+← or the mouse's back button go back to the library (not while typing in a
  // box, or with a window open on top: keylayers.ts).
  const layer = useLayer(true, { name: 'settings', onBack: () => nav.go({ name: 'library' }) });
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!layer.mine()) return;
      if (e.altKey && e.key === 'ArrowLeft' && !e.ctrlKey) {
        e.preventDefault();
        nav.go({ name: 'library' });
        return;
      }
      if ((e.key !== 'Escape' && e.key !== 'Backspace') || e.defaultPrevented || e.ctrlKey || e.altKey || e.metaKey) return;
      const t = e.target as HTMLElement | null;
      const typing = !!t && (t.isContentEditable || t.tagName === 'TEXTAREA' || t.tagName === 'SELECT'
        || (t.tagName === 'INPUT' && !['checkbox', 'radio', 'range', 'button', 'color'].includes((t as HTMLInputElement).type)));
      if (typing || document.querySelector('.modal-back, [role="dialog"], [role="menu"]')) return;
      e.preventDefault();
      nav.go({ name: 'library' });
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [nav]);

  return (
    <>
      <TopBar title="Settings">
        <button type="button" className="btn btn-sm" onClick={() => nav.go({ name: 'library' })}>
          <BackIcon /> Back to library
        </button>
      </TopBar>
      <div className="settings">
        <nav aria-label="Settings sections">
          <SettingsSearchBox q={q} setQ={setQ} onKey={search.onKey} />
          {SETTINGS_PAGES.map(([id, label]) => (
            <button key={id} type="button" className={section === id && !q.trim() ? 'active' : ''} onClick={() => { setQ(''); goTo(id); }}>
              {label}
            </button>
          ))}
        </nav>
        {q.trim() ? <main>{search.list}</main> : <main key={section}>
          <ErrorBox error={error} />
          {section === 'appearance' && (
            <>
              <section className="section">
                <h2>Accent colour</h2>
                <p className="muted" style={{ margin: 0 }}>Used for buttons, selections and highlights. The rest of the app always stays dark.</p>
                <div className="swatches" role="radiogroup" aria-label="Accent colour">
                  {ACCENTS.map((a) => (
                    <button key={a.hex} type="button" role="radio" aria-checked={cfg.accent === a.hex}
                      className={`swatch${cfg.accent === a.hex ? ' checked' : ''}`} onClick={() => update({ ...cfg, accent: a.hex })}>
                      <span className="dot" style={{ background: a.hex }} />
                      {a.name}
                    </button>
                  ))}
                  <label className={`swatch${custom ? ' checked' : ''}`}>
                    <span className="dot" style={{ background: custom ? visibleAccent(cfg.accent) : 'conic-gradient(#2ec4b6, #5b9cf0, #a78bfa, #f07a8c, #e8a54b, #9ccc54, #2ec4b6)' }} />
                    Custom…
                    <input type="color" value={cfg.accent} aria-label="Custom accent colour"
                      onChange={(e) => update({ ...cfg, accent: e.target.value.toLowerCase() })} />
                  </label>
                </div>
                {custom && visibleAccent(cfg.accent) !== cfg.accent && (
                  <p className="faint" role="status" style={{ margin: 0 }}>The colour you picked is too dark to see on the dark background, so a lighter shade of it is used.</p>
                )}
              </section>

              <div className="divider" />

              <section className="section">
                <h2>Look</h2>
                <div className="setting">
                  <div className="text">
                    <label className="title" htmlFor="style">Background</label>
                    <span className="desc">Always dark; choose how dark and which tint.</span>
                  </div>
                  <select id="style" className="input" value={look.style} onChange={(e) => setLook({ style: e.target.value as LookSettings['style'] })}>
                    {STYLES.map((x) => <option key={x.id} value={x.id}>{x.label}</option>)}
                  </select>
                </div>
                <div className="setting">
                  <div className="text">
                    <label className="title" htmlFor="uiscale">Interface size · {Math.round(size.value * 100)}%</label>
                    <span className="desc">Also Ctrl + plus and Ctrl + minus anywhere; Ctrl + 0 or Ctrl + * resets it. The slider is used when you let go of it.</span>
                  </div>
                  <input id="uiscale" type="range" min={0.5} max={2} step={0.05} {...size} />
                </div>
                <div className="setting">
                  <div className="text">
                    <label className="title" htmlFor="tgap">Space between tiles · {look.tileGap}px</label>
                    <span className="desc">The gap between pictures in the library. 0 puts them edge to edge.</span>
                  </div>
                  <input id="tgap" type="range" min={0} max={30} step={1} value={look.tileGap} onChange={(e) => setLook({ tileGap: Number(e.target.value) })} />
                </div>
                <div className="setting">
                  <div className="text">
                    <label className="title" htmlFor="trad">Tile corners · {look.tileRadius === 0 ? 'square' : `${look.tileRadius}px round`}</label>
                    <span className="desc">How round the corners of pictures and folders in the library are.</span>
                  </div>
                  <input id="trad" type="range" min={0} max={20} step={1} value={look.tileRadius} onChange={(e) => setLook({ tileRadius: Number(e.target.value) })} />
                </div>
                <Toggle title="Show name, size and length on the tile under the mouse" desc="Shown along the bottom of the tile; the badges move out of its way."
                  on={look.hoverInfo} set={(v) => setLook({ hoverInfo: v })} />
                <Toggle title="Crop square tiles around faces" desc="Uses face recognition: tiles keep faces in view instead of the middle of the picture."
                  on={look.faceCrop} set={(v) => setLook({ faceCrop: v })} />
                <Toggle title="Scroll preview beside the scrollbar" desc="In long folders, a wider strip next to the scrollbar: point at it to see small pictures from that spot, click or drag on it to jump there."
                  on={look.minimap !== false} set={(v) => setLook({ minimap: v })} />
                <Toggle title="Fan out folder cards on hover" desc="Folders with several pictures spread their back cards out to the sides while you point at them."
                  on={!!look.fanCards} set={(v) => setLook({ fanCards: v })} />
                <Toggle title="Compact sidebar" desc="Only icons and folder pictures; names show when you point at them. The button at the top of the sidebar switches it too."
                  on={look.sidebarRail} set={(v) => setLook({ sidebarRail: v })} />
                <div className="setting">
                  <div className="text">
                    <span className="title">Folder panel width · {look.sidebarRail ? 'compact' : `${cleanSideWidth(look.sidebarWidth)} px`}</span>
                    <span className="desc">Drag the folder panel’s right edge in the library to make it wider or narrower; drag it all the way narrow for the compact sidebar. Double-click the edge to reset it.</span>
                  </div>
                  <button type="button" className="btn btn-sm" disabled={!look.sidebarRail && cleanSideWidth(look.sidebarWidth) === SIDE_DEFAULT}
                    onClick={() => setLook({ sidebarRail: false, sidebarWidth: SIDE_DEFAULT })}>Reset width</button>
                </div>
                <div className="setting">
                  <div className="text">
                    <span className="title">Top bar buttons</span>
                    <span className="desc">Right-click the top bar in the library and choose “Customise top bar” to hide buttons or change their order.</span>
                  </div>
                  <button type="button" className="btn btn-sm" disabled={!look.topBar.length} onClick={() => setLook({ topBar: [] })}>Reset top bar</button>
                </div>
              </section>

              <div className="divider" />

              <section className="section">
                <h2>Library grid</h2>
                <div className="setting">
                  <div className="text">
                    <label className="title" htmlFor="grid-preview">Play videos and GIFs in the grid</label>
                    <span className="desc">Right on their tiles, always without sound. The Preview menu in the library’s top bar is the same choice.</span>
                  </div>
                  <select id="grid-preview" className="input" value={cfg.preview} onChange={(e) => update({ ...cfg, preview: e.target.value as AppConfig['preview'] })}>
                    {PREVIEWS.map((p) => <option key={p.id} value={p.id}>{p.label}</option>)}
                  </select>
                </div>
                <Toggle title="Show the whole video on hover" desc="The video or GIF under the mouse is shown uncropped while it plays." disabled={cfg.preview === 'off'}
                  on={!!cfg.wholeOnHover} set={(v) => update({ ...cfg, wholeOnHover: v })} />
                <Toggle title="Lightest video previews" desc="The grid always plays small preview clips. Off: the video under the mouse plays itself, in full quality. On: it plays its clip too." disabled={cfg.preview === 'off'}
                  on={cfg.previewQuality === 'tiny'} set={(v) => update({ ...cfg, previewQuality: v ? 'tiny' : 'auto' })} />
                <Toggle title="Show pictures at their true shape" desc="Nothing is cropped. Off: tiles of the same size with the edges cropped. Also in the library’s View ▾ menu."
                  on={!!cfg.gridShape} set={(v) => update({ ...cfg, gridShape: v })} />
              </section>

              <div className="divider" />

              <section className="section">
                <h2>After unlocking</h2>
                <Toggle title="Show Today's pick" desc="Once a day, one of your pictures or videos pops up after you unlock. Turn off if you'd rather go straight to the library."
                  on={cfg.todaysPick !== false} set={(v) => update({ ...cfg, todaysPick: v })} />
                <LeftOutFolders />
              </section>
            </>
          )}
          {section === 'viewer' && (
            <>
              <section className="section">
                <h2>Picture scaling</h2>
                <p className="muted" style={{ margin: 0 }}>The same three choices are in the viewer's “View” menu.</p>
                <Toggle title="Smooth when shrinking to fit" desc="High-quality resampling for pictures bigger than the window. Off shows hard pixels."
                  on={viewer.smoothFit} set={(v) => setViewer({ smoothFit: v })} />
                <Toggle title="Smooth when zoomed in" desc="Off keeps every pixel a crisp square when you zoom in, which suits pixel art. Press P in the viewer to switch."
                  on={viewer.smoothZoom} set={(v) => setViewer({ smoothZoom: v })} />
                <Toggle title="Sharpen after smoothing" desc="A light sharpening pass on smoothed pictures."
                  on={viewer.sharpen} set={(v) => setViewer({ sharpen: v })} />
              </section>

              <div className="divider" />

              <section className="section">
                <h2>Around the picture</h2>
                <Toggle title="Soft colour glow behind pictures" desc="Instead of plain black, a blurred, darkened copy of the picture fills the space around it."
                  on={viewer.ambient} set={(v) => setViewer({ ambient: v })} />
                <Toggle title="Show boxes around faces" desc="Found faces get a box with the person's name. Click a box to see everything of that person, or to say who it is. The face button in the viewer switches this too, and the choice is remembered."
                  on={faceBoxesOn} set={setFaceBoxes} />
                <Toggle title="Open and close animation" desc="Pictures grow out of their tile when you open them and shrink back into it when you close the viewer. Off opens and closes instantly."
                  on={viewer.openCloseAnim !== false} set={(v) => setViewer({ openCloseAnim: v })} />
              </section>

              <div className="divider" />

              <section className="section">
                <h2>Arrow keys in videos</h2>
                <div className="setting">
                  <div className="text">
                    <label className="title" htmlFor="seek-small">← and → jump</label>
                    <span className="desc">On pictures the arrow keys still go to the previous and next item.</span>
                  </div>
                  <span className="row"><SecondsBox id="seek-small" max={600} value={viewer.seekSeconds} set={(v) => setViewer({ seekSeconds: v })} /> seconds</span>
                </div>
                <div className="setting">
                  <div className="text">
                    <label className="title" htmlFor="seek-big">Shift + ← and → jump</label>
                    <span className="desc">Ctrl + ← and → step one frame (and pause). Ctrl + Space and Shift + Space go to the next and previous item.</span>
                  </div>
                  <span className="row"><SecondsBox id="seek-big" max={3600} value={viewer.seekBigSeconds} set={(v) => setViewer({ seekBigSeconds: v })} /> seconds</span>
                </div>
              </section>

              <div className="divider" />

              <section className="section">
                <h2>Moving on</h2>
                <Toggle title="Drag or click at the sides to move on" desc="Drag sideways beside the picture, or click at the far left or right, for the previous or next item. Also in the viewer’s View ▾ menu."
                  on={viewer.swipeNav !== false} set={(v) => setViewer({ swipeNav: v })} />
                <Toggle title="Show the time to the next slide" desc="In a slideshow, a small ring around the Slideshow button runs down until the next item comes."
                  on={viewer.slideRing !== false} set={(v) => setViewer({ slideRing: v })} />
              </section>

              <div className="divider" />

              <section className="section">
                <h2>Sound</h2>
                <Toggle title="Play with sound" desc="Videos you open start with sound. The speaker button and M in the viewer switch the same thing, and what you choose there is remembered here."
                  on={!viewer.muted && viewer.soundVolume > 0} set={(v) => rememberSound(!v, v ? unmuteVolume(viewer.soundVolume) : viewer.soundVolume)} />
                <div className="setting">
                  <div className="text">
                    <label className="title" htmlFor="volume">Volume · {Math.round(viewer.soundVolume * 100)}%</label>
                    <span className="desc">How loud videos start. The volume you last used in the viewer; music files have their own.</span>
                  </div>
                  <input id="volume" type="range" min={0} max={1} step={0.05} value={viewer.soundVolume} onChange={(e) => rememberSound(Number(e.target.value) === 0, Number(e.target.value))} />
                </div>
              </section>

              <div className="divider" />

              <section className="section">
                <h2>Clean full screen</h2>
                <Toggle title="Show controls while the mouse moves" desc="They fade away again after a moment. When off, only the keyboard controls playback."
                  on={cfg.fullscreenControlsOnMouse} set={(v) => update({ ...cfg, fullscreenControlsOnMouse: v })} />
              </section>

              <div className="divider" />

              <section className="section">
                <h2>River</h2>
                <div className="setting">
                  <div className="text">
                    <span className="title">Discovery river</span>
                    <span className="desc">Its speed, direction, layers, and whether pictures or faces float by are set in the river itself: move the mouse to the bottom of it. They are remembered.</span>
                  </div>
                  <button type="button" className="btn btn-sm" disabled={!Object.entries(RIVER).some(([k, v]) => String(viewer[k as keyof typeof RIVER] ?? v) !== String(v))}
                    onClick={() => setViewer(RIVER)}>Reset river</button>
                </div>
              </section>
            </>
          )}
          {section === 'security' && (
            <>
              <section className="section">
                <h2>Auto-lock</h2>
                {nav.app.session && !autoLocks(nav.app.session) && (
                  <div className="info" role="note">
                    This vault has no password, so it never locks by itself; these settings apply to vaults with a password.
                    You can still lock it by hand with the Lock button or {keyText(cfg.lock.panicKey || USUAL_PANIC_KEY)}.
                  </div>
                )}
                <div className="setting">
                  <div className="text">
                    <label className="title" htmlFor="idle">Lock when I’m idle for</label>
                    <span className="desc">
                      Idle means no mouse or keyboard use {cfg.lock.idleWholePc ? 'on this PC' : 'in this app'} <b style={{ color: '#d6d4cf', fontWeight: 500 }}>and</b> nothing playing.
                      A running slideshow, video or multi-screen never counts as idle.
                    </span>
                  </div>
                  <select id="idle" className="input" value={cfg.lock.idleMinutes}
                    onChange={(e) => setLock({ idleMinutes: Number(e.target.value) })}>
                    <option value={0}>Never</option>
                    <option value={5}>5 minutes</option>
                    <option value={15}>15 minutes</option>
                    <option value={30}>30 minutes</option>
                    <option value={60}>1 hour</option>
                  </select>
                </div>
                <div className="setting">
                  <div className="text">
                    <label className="title" htmlFor="idle-where">What counts as using it</label>
                    <span className="desc">
                      This app: only the mouse and keyboard in Media Vault’s window count, so it also locks while you work in another program.
                      The whole PC: it stays open as long as you use the PC at all, in any program. For the idle time above and the 1 hour below.
                    </span>
                  </div>
                  <select id="idle-where" className="input" value={cfg.lock.idleWholePc ? 'pc' : 'app'} onChange={(e) => setLock({ idleWholePc: e.target.value === 'pc' })}>
                    <option value="app">This app</option>
                    <option value="pc">The whole PC</option>
                  </select>
                </div>
                <Toggle title="Lock when Windows locks or the PC sleeps" desc="Recommended. Happens even during a slideshow."
                  on={cfg.lock.onSystemLock} set={(v) => setLock({ onSystemLock: v })} />
                <Toggle title="Lock when the app is minimised" desc="Off by default, so minimising a playing video is fine."
                  on={cfg.lock.onMinimize} set={(v) => setLock({ onMinimize: v })} />
                <Toggle title="Lock after 1 hour without input, even while playing" desc="A safety net in case you fall asleep watching."
                  on={cfg.lock.safetyNetMinutes > 0} set={(v) => setLock({ safetyNetMinutes: v ? 60 : 0 })} />
                <PanicKeyRow value={cfg.lock.panicKey || USUAL_PANIC_KEY} onChange={(panicKey) => void setLock({ panicKey })} />
              </section>

              <div className="divider" />

              <VaultSection nav={nav} />

              <div className="divider" />

              <PrivacySection cfg={cfg} update={update} />
            </>
          )}
          {section === 'storage' && (
            <>
              <StorageSection />

              <div className="divider" />

              <CheckAndExportSection />
            </>
          )}
          {section === 'space' && <FreeSpaceSection cfg={cfg} />}
          {section === 'second' && <SecondCopySection />}
          {section === 'phone' && <PhoneTransferSection />}
          {section === 'background' && <BackgroundSection cfg={cfg} update={update} />}
          {section === 'ai' && <AiSection viewer={viewer} setViewer={setViewer} poor={<PoorFaceSettingsView value={cfg.poorFaces} onChange={(poorFaces) => update({ ...cfg, poorFaces })} />} />}
          {section === 'about' && (
            <>
              <section className="section">
                <AboutTitle />
                <p className="muted" style={{ margin: 0, lineHeight: 1.6 }}>
                  Works fully offline. Vaults use AES-256-GCM encryption with an Argon2id-protected password. Each vault folder
                  contains FORMAT.md, a plain description of how it’s stored, and the app folder includes vault-export.exe,
                  which can decrypt a vault back into normal files without this app.
                </p>
              </section>

              <div className="divider" />

              <UpdateSection />

              <div className="divider" />

              <EngineSection cfg={cfg} update={update} />
            </>
          )}
        </main>}
      </div>
      {window3d && <DepthSettingsDialog prefs={viewer} find={window3d} onClose={() => setWindow3d(null)} />}
    </>
  );
}

/** The river's settings as they were at first. */
const RIVER = {
  riverFlow: DEFAULT_VIEWER.riverFlow, riverDensity: DEFAULT_VIEWER.riverDensity, riverLayers: DEFAULT_VIEWER.riverLayers, riverDir: DEFAULT_VIEWER.riverDir,
  riverMode: DEFAULT_VIEWER.riverMode, riverKinds: DEFAULT_VIEWER.riverKinds, riverPeople: DEFAULT_VIEWER.riverPeople, riverFaceMin: DEFAULT_VIEWER.riverFaceMin,
};

/** A number of seconds: used on Enter or when you leave the box, never half typed. Emptied: it stays what it was. */
function SecondsBox({ id, value, max, set }: { id: string; value: number; max: number; set: (v: number) => void }) {
  const [typed, setTyped] = useState<string | null>(null);
  const use = () => {
    if (typed == null) return;
    setTyped(null);
    const n = Math.max(1, Math.min(max, Number(typed)));
    if (typed.trim() && Number.isFinite(n) && n !== value) set(n);
  };
  const last = useRef(use);
  last.current = use;
  useEffect(() => () => last.current(), []);
  return (
    <input id={id} className="input small" type="number" min={1} max={max} value={typed ?? value} onChange={(e) => setTyped(e.target.value)}
      onBlur={use} onKeyDown={(e) => e.key === 'Enter' && use()} />
  );
}

function VaultSection({ nav }: { nav: Nav }) {
  const min = nav.app.minPasswordChars;
  const [current, setCurrent] = useState('');
  const [password, setPassword] = useState('');
  const [confirm, setConfirm] = useState('');
  const [busy, setBusy] = useState<'pw' | 'rk' | 'off' | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [done, setDone] = useState(false);
  const [rkCurrent, setRkCurrent] = useState('');
  const [rkError, setRkError] = useState<string | null>(null);
  const hasPassword = nav.app.session?.hasPassword !== false;
  const [offCurrent, setOffCurrent] = useState('');
  const [offError, setOffError] = useState<string | null>(null);
  const [confirmOff, setConfirmOff] = useState(false);
  const [switched, setSwitched] = useState<'off' | 'on' | null>(null);

  async function turnOff() {
    setOffError(null);
    setBusy('off');
    try {
      await api.turnPasswordOff(offCurrent);
      setOffCurrent('');
      setCurrent('');
      setRkCurrent('');
      await nav.refresh();
      setSwitched('off');
    } finally {
      setBusy(null);
    }
  }

  async function setOne(e: React.FormEvent) {
    e.preventDefault();
    setBusy('pw');
    setError(null);
    try {
      await api.setPassword(password);
      setPassword('');
      setConfirm('');
      await nav.refresh();
      setSwitched('on');
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(null);
    }
  }

  async function change(e: React.FormEvent) {
    e.preventDefault();
    setBusy('pw');
    setError(null);
    setDone(false);
    try {
      await api.changePassword(current, password);
      setCurrent('');
      setPassword('');
      setConfirm('');
      setDone(true);
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(null);
    }
  }

  async function newRecovery(e: React.FormEvent) {
    e.preventDefault();
    setBusy('rk');
    setRkError(null);
    try {
      const r = await api.resetRecovery(rkCurrent);
      setRkCurrent('');
      nav.go({ name: 'words', words: r.words, context: r.sure ? 'reset' : 'unsure' });
    } catch (err) {
      setRkError((err as Error).message);
      setBusy(null);
    }
  }

  const recoveryForm = (
    <>
    <CheckWords />

    <div className="divider" />

    <form className="section" onSubmit={newRecovery} style={{ maxWidth: 520 }}>
      <h2>New recovery key</h2>
      <p className="muted" style={{ margin: 0, lineHeight: 1.6 }}>
        Makes 24 new words and turns the old ones off. Use this if your paper copy was lost or someone may have seen it.
      </p>
      {hasPassword && (
        <div className="field">
          <label htmlFor="rkcur">Current password</label>
          <input id="rkcur" className="input" type="password" autoComplete="current-password" value={rkCurrent} onChange={(e) => setRkCurrent(e.target.value)} />
        </div>
      )}
      <ErrorBox error={rkError} />
      <div>
        <button type="submit" className="btn" disabled={!!busy || (hasPassword && !rkCurrent)}>
          {busy === 'rk' ? <Busy label="Making new key…" /> : 'Make a new recovery key'}
        </button>
      </div>
    </form>
    </>
  );

  // Not encrypted (or being changed): only the encryption choice applies.
  if (nav.app.session?.encrypted === false || nav.app.session?.converting) {
    return <EncryptionSection nav={nav} />;
  }

  if (!hasPassword) {
    return (
      <>
        <EncryptionSection nav={nav} />

        <div className="divider" />

        <form className="section" onSubmit={setOne} style={{ maxWidth: 520 }}>
          <h2>Set a password</h2>
          {switched === 'off' && <div className="info" role="status">The password is off. This vault now opens without asking.</div>}
          <div className="notice" role="note">
            <WarnIcon />
            <span>This vault has no password. {NO_PASSWORD_WARNING}</span>
          </div>
          <p className="muted" style={{ margin: 0, lineHeight: 1.6 }}>
            With a password, the vault asks for it every time it opens and locks by itself again. Instant: your files
            aren’t re-encrypted. Your recovery words keep working.
          </p>
          <PasswordPair password={password} confirm={confirm} onPassword={setPassword} onConfirm={setConfirm} min={min} label="New password" />
          <ErrorBox error={error} />
          <div>
            <button type="submit" className="btn btn-primary" disabled={!!busy || !passwordsOk(password, confirm, min)}>
              {busy === 'pw' ? <Busy label="Setting…" /> : 'Set a password'}
            </button>
          </div>
        </form>

        <div className="divider" />

        {recoveryForm}
      </>
    );
  }

  return (
    <>
      <EncryptionSection nav={nav} />

      <div className="divider" />

      <form className="section" onSubmit={change} style={{ maxWidth: 520 }}>
        <h2>Change password</h2>
        <p className="muted" style={{ margin: 0 }}>Instant: your files aren’t re-encrypted. Your recovery words keep working.</p>
        <div className="field">
          <label htmlFor="cur">Current password</label>
          <input id="cur" className="input" type="password" autoComplete="current-password" value={current} onChange={(e) => setCurrent(e.target.value)} />
        </div>
        <PasswordPair password={password} confirm={confirm} onPassword={setPassword} onConfirm={setConfirm} min={min} label="New password" />
        <ErrorBox error={error} />
        {done && <div className="info" role="status">Password changed.</div>}
        {switched === 'on' && <div className="info" role="status">Password set. This vault now asks for it when it opens.</div>}
        <div>
          <button type="submit" className="btn btn-primary" disabled={!!busy || !current || !passwordsOk(password, confirm, min)}>
            {busy === 'pw' ? <Busy label="Changing…" /> : 'Change password'}
          </button>
        </div>
      </form>

      <div className="divider" />

      {recoveryForm}

      <div className="divider" />

      <form className="section" style={{ maxWidth: 520 }} onSubmit={(e) => { e.preventDefault(); setOffError(null); setConfirmOff(true); }}>
        <h2>Turn the password off</h2>
        <p className="muted" style={{ margin: 0, lineHeight: 1.6 }}>
          The vault then opens without asking and never locks by itself. {NO_PASSWORD_WARNING} Your files aren’t
          re-encrypted, and your recovery words keep working. You can set a password again any time.
        </p>
        <div className="field">
          <label htmlFor="offcur">Current password</label>
          <input id="offcur" className="input" type="password" autoComplete="current-password" value={offCurrent} onChange={(e) => setOffCurrent(e.target.value)} />
        </div>
        <ErrorBox error={offError} />
        <div>
          <button type="submit" className="btn" disabled={!!busy || !offCurrent}>
            {busy === 'off' ? <Busy label="Turning off…" /> : 'Turn the password off…'}
          </button>
        </div>
      </form>
      {confirmOff && (
        <ConfirmDialog title="Turn the password off?" confirm="Turn it off" danger
          onConfirm={async () => {
            try {
              await turnOff();
            } catch (err) {
              setOffError((err as Error).message);
            }
          }}
          onClose={() => setConfirmOff(false)}>
          {NO_PASSWORD_WARNING} Copies and backups of the folder too. The vault won’t ask for anything when it opens.
        </ConfirmDialog>
      )}
    </>
  );
}

/** When a backup was made, e.g. "Tuesday 27 October, 14:05". */
function backupDate(ms: number): string {
  return new Date(ms).toLocaleString(undefined, { weekday: 'long', day: 'numeric', month: 'long', hour: '2-digit', minute: '2-digit' });
}

/** "5 minutes ago", "3 hours ago", "2 days ago". */
function timeAgo(ms: number, now = Date.now()): string {
  const min = Math.max(0, Math.round((now - ms) / 60_000));
  if (min < 1) return 'just now';
  if (min < 60) return `${min} ${min === 1 ? 'minute' : 'minutes'} ago`;
  const h = Math.round(min / 60);
  if (h < 24) return `${h} ${h === 1 ? 'hour' : 'hours'} ago`;
  const d = Math.round(h / 24);
  return `${d} ${d === 1 ? 'day' : 'days'} ago`;
}

function StorageSection() {
  const [info, setInfo] = useState<StorageInfo | null>(null);
  const [data, setData] = useState<DataInfo | null>(null);
  const [restored, setRestored] = useState<string | null>(null);
  const [backups, setBackups] = useState<LibraryBackup[]>([]);
  const [restoring, setRestoring] = useState<LibraryBackup | null>(null);
  const loadData = () => {
    api.libraryBackups().then(setBackups).catch(() => {});
    return api.dataInfo().then(setData).catch(() => {});
  };
  const busy = useJobs().find((j) => j.id === 'storage' && !j.endedAt);
  const [done, setDone] = useState<StorageDone | null>(null);
  const [err, setErr] = useState<string | null>(null);
  useEffect(() => {
    api.storageInfo().then(setInfo).catch((e) => setErr(String(e)));
    void loadData();
    const off = onEvent<StorageDone>('storage-done', (d) => {
      setDone(d);
      api.storageInfo().then(setInfo).catch(() => {});
    });
    return () => void off.then((u) => u());
  }, []);
  const pack = async () => {
    setDone(null);
    setErr(null);
    try {
      await startStorage('convert');
    } catch (e) {
      setErr(errText(e));
    }
  };
  return (
    <section className="section">
      <h2>Storage</h2>
      <p className="muted" style={{ margin: 0, lineHeight: 1.6 }}>
        Items and thumbnails are packed into a few large files (about 1 GB each), so backups and cloud services with
        file-count limits have little to handle. To have it twice, see Second copy on the left (or copy the whole vault folder by hand; it stays encrypted).
      </p>
      <ErrorBox error={err} />
      {info && (
        <div className="stats" style={{ flexWrap: 'wrap' }}>
          <div className="stat"><span className="faint" style={{ fontSize: 12 }}>Files in the vault folder</span><b>{info.files.toLocaleString()}</b></div>
          <div className="stat"><span className="faint" style={{ fontSize: 12 }}>Size</span><b>{formatBytes(info.totalBytes)}</b></div>
          <div className="stat"><span className="faint" style={{ fontSize: 12 }}>Pack files</span><b>{info.packFiles}</b></div>
          {data && <div className="stat"><span className="faint" style={{ fontSize: 12 }}>Library</span><b>{formatBytes(data.libraryBytes)}</b></div>}
        </div>
      )}
      <GrowthSpark />
      {info && info.looseObjects > 0 && (
        <div className="setting">
          <div className="text">
            <span className="title">Tidy storage · {info.looseObjects.toLocaleString()} separate files</span>
            <span className="desc">This vault was made by the first version, which kept every item in its own file. Tidying puts them into a few large files, checks every copy, and only then removes the separate files. Safe to interrupt.</span>
          </div>
          <button type="button" className="btn btn-primary" disabled={!!busy} onClick={() => void pack()}>Tidy now</button>
        </div>
      )}
      {busy && <div className="info">{busy.label}… {busy.total ? `${busy.done.toLocaleString()} / ${busy.total.toLocaleString()}` : ''}</div>}
      {done && !busy && <div className={done.ok ? 'info' : 'error'}>{done.message}</div>}
      <h2 style={{ marginTop: 18 }}>Library backups</h2>
      <p className="muted" style={{ margin: 0, lineHeight: 1.6 }}>
        The vault keeps earlier copies of the library (your folders, tags, people… not your files) in case the main copy gets
        damaged: the newest three, the first one of each of the last 7 days, and one for each of the last 4 weeks (fewer when the
        drive is nearly full). You can go back to one of them. They stay encrypted.
      </p>
      {data?.backupTrouble && <div className="notice">The last backup of the library couldn't be made: {data.backupTrouble} The library itself is saved.</div>}
      {restored && <div className="info">{restored}</div>}
      {backups.length > 0 ? (
        <div className="backup-list">
          {backups.map((b) => (
            <div key={b.name} className="backup-row">
              <span className="when">
                <b>{backupDate(b.atMs)}</b>
                <span className="faint" style={{ fontSize: 12 }}>{timeAgo(b.atMs)} · {formatBytes(b.bytes)}{b.beforeUpgrade && ' · from before the app’s update'}</span>
              </span>
              <button type="button" className="btn btn-sm" onClick={() => setRestoring(b)}>Restore…</button>
            </div>
          ))}
        </div>
      ) : (
        <p className="faint" style={{ margin: 0 }}>No backups yet. One is made with the next change.</p>
      )}
      {restoring && (
        <ConfirmDialog title="Go back to this backup?" confirm="Restore" onClose={() => setRestoring(null)}
          onConfirm={async () => {
            await api.restoreLibraryBackup(restoring.name);
            // The whole window loads the library again (nothing from before stays on screen).
            if (inTauri) location.reload();
            else {
              setRestored(`The library is back to how it was on ${backupDate(restoring.atMs)}.`);
              await loadData();
            }
          }}>
          Your library goes back to how it was on {backupDate(restoring.atMs)}. Changes since then are lost.
          The current library is kept as a backup first. Your files in the vault are not touched.
        </ConfirmDialog>
      )}
    </section>
  );
}

function PrivacySection({ cfg, update }: { cfg: AppConfig; update: (c: AppConfig) => Promise<void> }) {
  // As it is since this start (null: not asked for then; false: the engine wouldn't).
  const [now, setNow] = useState<boolean | null>(null);
  useEffect(() => {
    api.enginePrivate().then(setNow).catch(() => {});
  }, []);
  const wanted = !!cfg.enginePrivate;
  return (
      <section className="section">
        <h2>Privacy</h2>
        <Toggle title="Hide this window from screenshots and screen sharing"
          desc="Screenshots, screen recordings and screen sharing (Discord, Zoom…) show a black window instead. Turn off when you want to share your screen."
          on={cfg.blockCapture !== false} set={(v) => update({ ...cfg, blockCapture: v })} />
        <Toggle title="Remove camera info, location and dates from files I export or share"
          desc="For exports, encrypted .7z files and dragging or copying to Explorer. Cleans JPEG, PNG, WebP and GIF pictures and MP4/MOV videos (turned pictures stay the right way up); other files go out as they are. Your files in the vault are never changed."
          on={!!cfg.stripMetadata} set={(v) => update({ ...cfg, stripMetadata: v })} />
        <Toggle title="Keep nothing of the web engine on the disk"
          desc="When memory is short, the web engine that draws this window may write a picture it is showing to the disk, unencrypted. With this on it never can, and what it had kept is deleted. The app may then start a little slower, and so may the first 3D view after each start; a very big picture could fail to open when memory is short. Takes effect the next time the app starts."
          on={wanted} set={(v) => update({ ...cfg, enginePrivate: v })} />
        {wanted && now === false && (
          <div className="notice" role="note">
            The web engine couldn’t start this way, so it runs as usual. To try once more, turn this off and on again, then restart the app.
          </div>
        )}
      </section>
  );
}

function CheckAndExportSection() {
  const t = useTasks();
  const [exporting, setExporting] = useState(false);
  return (
    <>
      <section className="section">
        <h2>Check for damage</h2>
        <p className="muted" style={{ margin: 0, lineHeight: 1.6 }}>
          Reads every item, thumbnail, preview clip and library backup in full and checks it against its encryption seal, so even
          a single changed byte on the disk is found. Takes a while for big vaults; you can keep using the app, and stop it at any time: the next check goes on from there.
        </p>
        <LastCheckLine />
        <CheckButtons />
        {t.checkResult && 'report' in t.checkResult && <DamageReportView report={t.checkResult.report} />}
        {t.checkResult && 'error' in t.checkResult && <div className="error">{t.checkResult.error}</div>}
      </section>

      <div className="divider" />

      <section className="section">
        <h2>Export decrypted</h2>
        <p className="muted" style={{ margin: 0, lineHeight: 1.6 }}>
          Write everything back out as ordinary files, with the original names and folders. You can also export a single
          folder or a selection from its menu in the library.
        </p>
        <div>
          <button type="button" className="btn" disabled={!!t.exporting || t.exportStarting} onClick={() => setExporting(true)}>
            <ExportIcon /> Export everything…
          </button>
        </div>
        {exporting && <ExportDialog request={{ all: true }} what="everything" onClose={() => setExporting(false)} />}
        {t.exporting && <div className="info">Exporting… {t.exporting.done.toLocaleString()} / {t.exporting.total.toLocaleString()}</div>}
        {t.exportDone && (
          <div className={t.exportDone.error ? 'error' : 'info'}>
            {t.exportDone.error ?? `${t.exportDone.exported.toLocaleString()} files written to ${t.exportDone.folder}${t.exportDone.cancelled ? ' (stopped early)' : ''}.`}
          </div>
        )}
      </section>
    </>
  );
}

/** "Media Vault · build 117": the number of the release this is. */
function AboutTitle() {
  const [build, setBuild] = useState<string | null>(null);
  useEffect(() => {
    api.engineInfo().then((e) => setBuild(e.build ?? null)).catch(() => {});
  }, []);
  const n = !build ? '' : /^\d+$/.test(build) ? ` · build ${build}` : ' · test build';
  return <h2>Media Vault{n}</h2>;
}

function EngineSection({ cfg, update }: { cfg: AppConfig; update: (c: AppConfig) => Promise<void> }) {
  const [engine, setEngine] = useState<EngineInfo | null>(null);
  const [retried, setRetried] = useState(false);
  useEffect(() => {
    api.engineInfo().then(setEngine).catch(() => {});
  }, []);
  return (
      <section className="section">
        <h2>Web engine</h2>
        <p className="muted" style={{ margin: 0, lineHeight: 1.6 }}>
          The app draws its window and plays videos with Microsoft's WebView2 engine. The full package brings its own copy,
          so Windows updates can't change how things play.
        </p>
        {engine && (
          <div className="info">
            {engine.mode === 'builtin' && <>Using the built-in engine{engine.version ? ` (version ${engine.version})` : ''}.</>}
            {engine.mode === 'system' && (engine.available ? 'Using the engine that comes with Windows (the built-in one is turned off).' : "Using the engine that comes with Windows. This copy of the app doesn't include its own.")}
            {engine.mode === 'fallback' && <>The built-in engine didn't start last time, so the one that comes with Windows is used.</>}
          </div>
        )}
        {engine?.available && (
          <Toggle title="Use the built-in engine" desc="Takes effect the next time the app starts." on={cfg.builtinEngine !== false}
            set={(v) => update({ ...cfg, builtinEngine: v })} />
        )}
        {engine?.mode === 'fallback' && (
          <div>
            <button type="button" className="btn btn-sm" disabled={retried} onClick={() => { api.engineRetry(); setRetried(true); }}>
              {retried ? 'It will be tried at the next start' : 'Try the built-in engine again next time'}
            </button>
          </div>
        )}
      </section>
  );
}

/** When pictures nobody asked about are scanned for faces. */
const SCAN_WHEN: { id: ScanWhen; title: string; desc: string }[] = [
  { id: 'always', title: 'Always', desc: 'While the app is open. It rests while you use the window and goes slower while a video plays.' },
  { id: 'away', title: "Only when I'm away", desc: 'Starts when nobody has touched the keyboard or mouse for two minutes, and stops when you are back. Nothing is slowed down while you work, but it takes longer until new faces are found.' },
  { id: 'paused', title: 'Paused', desc: 'No faces are looked for, also after a restart, until you choose something else, press Carry on in People, or use “Scan for faces”. Faces found so far stay.' },
];

/** Things the app does by itself in the background: pause them, or turn them off. */
function BackgroundSection({ cfg, update }: { cfg: AppConfig; update: (c: AppConfig) => Promise<void> }) {
  // The face scan's Pause: the same one as on the People page (and remembered after a restart).
  const when = useFaceScanWhen();
  return (
    <>
      <section className="section">
        <h2>Face scan</h2>
        <p className="muted" style={{ margin: 0, lineHeight: 1.6 }}>
          New pictures and videos are looked at in the background to find faces. What you ask for with “Scan for faces” always starts
          at once and comes first; this is about everything else.
        </p>
        <div role="radiogroup" aria-label="When to scan for faces" className="depth-model-list">
          {SCAN_WHEN.map((w) => (
            <label key={w.id} className={`depth-model${when === w.id ? ' on' : ''}`}>
              <input type="radio" name="scan-when" checked={when === w.id} onChange={() => setFaceScanWhen(w.id)} />
              <span className="depth-model-text"><b>{w.title}</b><span className="faint">{w.desc}</span></span>
            </label>
          ))}
        </div>
      </section>

      <div className="divider" />

      <section className="section">
        <h2>Other background work</h2>
        <Toggle title="Make preview clips" on={cfg.makePreviews !== false} set={(v) => update({ ...cfg, makePreviews: v })}
          desc="A few seconds of small, silent video for each video and GIF (about 1 MB each), made once in the background. The grid plays these instead of the originals, so it stays smooth. Stop in the jobs ring stops this only until you open the vault next time." />
        <Toggle title="Make viewable copies of MOV, HEIC and similar files" on={cfg.viewableCopies !== false} set={(v) => update({ ...cfg, viewableCopies: v })}
          desc="Some pictures and videos can't be shown here as they are (HEIC, TIFF, MOV, MKV, AVI and a few more). When you add one, the original is kept untouched and a JPG or MP4 copy is made next to it, in the background. It uses the video tool and some extra space. Off: only the original is kept; right-click it for “Make a viewable copy”." />
        <Toggle title="Give back unused space automatically" on={cfg.autoReclaim !== false} set={(v) => update({ ...cfg, autoReclaim: v })}
          desc="After deleting for good (from the trash, emptying it, or after 30 days) and after each unlock, pack files that are at least a quarter unused space are rewritten in the background, a few GB at a time, and the old ones deleted. Smaller amounts follow while nobody is at the PC. Off: the space stays taken until you give it back in Free up space, or until the switch below does it. Space left by replaced thumbnails, previews and 3D data is freed too. Details in diagnostics.log." />
        <Toggle title="Check the vault for damage by itself" on={cfg.selfCheck !== false} set={(v) => update({ ...cfg, selfCheck: v })}
          desc="While nobody is at the PC, the vault is read through a few GB at a time, all of it about once a month. You only hear about it when something is damaged; what your second copy still has good is put right from it. The second copy is read back in the same way whenever its drive is connected, and put right from the vault." />
        <Toggle title="Remove deleted files' bytes right away" on={cfg.reclaimAll === true} set={(v) => update({ ...cfg, reclaimAll: v })}
          desc="Off: packs with only a little unused space are left as they are (what's deleted in them can't be read: its keys are gone). On: every pack holding anything deleted is rewritten, so nothing of it stays in the vault folder; this works by itself, also with the switch above off. Much more disk writing, and in a synced folder (OneDrive) whole packs are uploaded again." />
        <Toggle title="Notify me when long jobs finish"
          desc="A Windows notification when an import, export or scan that took a while finishes while you're in another app. It only gives counts, never names."
          on={cfg.notifyDone !== false} set={(v) => { setNotifyWhenDone(v); update({ ...cfg, notifyDone: v }); }} />
      </section>
    </>
  );
}

function AiSection(props: { poor?: React.ReactNode; viewer: ViewerSettings; setViewer: (patch: Partial<ViewerSettings>) => void }) {
  return (
    <>
      <FaceSection />

      {props.poor && <><div className="divider" />{props.poor}</>}

      <div className="divider" />

      <UpscalerSection />

      <div className="divider" />

      {/* The one place for every 3D setting ("More 3D settings…" in the viewer comes here). */}
      <div id="settings-3d" style={{ scrollMarginTop: 16 }}>
        <DepthSection viewer={props.viewer} setViewer={props.setViewer} />
      </div>
    </>
  );
}
