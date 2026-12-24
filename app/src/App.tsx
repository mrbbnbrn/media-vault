import { MessageStack } from './components/Messages';
import { TransferFailures } from './components/TransferFailures';
import { dropVaultMessages, say } from './messages';
import { forgetVault } from './vaultclosed';
import { watchWindowErrors } from './diagwatch';
import { ErrorBoundary } from './components/ErrorBoundary';
import { useCallback, useEffect, useRef, useState } from 'react';
import { continueIfNeeded, listenForEncryption } from './encryptionjob';
import { api, DEFAULT_LOOK, inTauri, onLocked, type AppState, type LockReason } from './api';
const inTauriNow = () => inTauri;
import { applyAccent } from './theme';
import { startPanicKey, tellPanicKey } from './panickey';
import { startSwitches } from './switches';
import { requestLock, setLockAsker, startKeepOpen } from './keepopen';
import { SaveGuard } from './components/SaveGuard';
import { CloseWhileRunning, LockWhileRunning } from './components/RunningWork';
import { configIsNewest, configMark, currentConfig, saveAppConfig, setPrefsConfig, useAppConfig } from './prefs';
import { applyLook, setZoom, zoomKey } from './look';
import { clearUndo } from './undo';
import { clearViewMemory } from './viewmemory';
import { startActivityTracking, stopAllPlaying } from './activity';
import { beginStep, clearPerf, setModelLogSource, setPerfJobs, startPerfObservers } from './perf';
import { clearJobs, jobList } from './jobs';
import { clearTransfer } from './transfer';
import { clearTasks } from './tasks';
import { tellUpdateNews } from './update';
import { clearFolderSamples } from './components/CoverImg';
import { Start } from './screens/Start';
import { CreateVault } from './screens/CreateVault';
import { RecoveryWords, type WordsContext } from './screens/RecoveryWords';
import { Recover } from './screens/Recover';
import { NewPassword } from './screens/NewPassword';
import type { LibView } from './screens/Library';
import type { ShowPlace, TitleCard } from './screens/Viewer';
import { lazyPart, preloadParts } from './lazypart';
import { MiniFrame } from './components/MiniFrame';
import { TitleBar } from './components/TitleBar';
import { useLibraryTabs, useTabKeys } from './tabs/useTabs';
import type { Box } from './flip';
import { playClose, revealTile } from './viewerflip';
import { viewKey } from './viewmemory';
import { startExternalDrops } from './drop';
import { startThumbnailer } from './media';
import { resetGrid, whenGridShown } from './firstgrid';
import { followFaceScanPause, startFaceScanner } from './ml/facescan';
import { setSettingsOpener, type SettingsPage } from './settingslink';
import { setFolderOpener, setViewOpener } from './folderlink';
import { startNativeAnalyser } from './ml/native';
import { setPreviewStopper, startPreviewMaker } from './previews';
import { startFingerprinter } from './fingerprint';
import { startResume3d } from './resume3d';
import { noteCutShort, startCutShort } from './cutshort';
import type { PlayItem } from './media';
import type { Order } from './playlist';
import { backTopLayer, noLayerOpen, screenStep } from './keylayers';

// Screens load when first needed (lazypart.tsx): the start screen comes up
// without compiling the library, viewer and settings first.
const Library = lazyPart(() => import('./screens/Library').then((m) => m.Library), true);
const Viewer = lazyPart(() => import('./screens/Viewer').then((m) => m.Viewer), true);
const Settings = lazyPart(() => import('./screens/Settings').then((m) => m.Settings));
const MultiScreen = lazyPart(() => import('./screens/MultiScreen').then((m) => m.MultiScreen));
const PerfPanel = lazyPart(() => import('./components/PerfPanel').then((m) => m.PerfPanel));

startPerfObservers();
watchWindowErrors();
void api.diagNote(`loaded · ${window.innerWidth}×${window.innerHeight} @${window.devicePixelRatio}x`);
setPerfJobs(() => jobList().filter((j) => !j.endedAt).map((j) => j.label));
setModelLogSource(() => (inTauriNow() ? api.modelsLog() : Promise.resolve([])));

export type Screen =
  | { name: 'start'; select?: string }
  | { name: 'create' }
  | { name: 'recover'; path: string; takeOver?: boolean }
  | { name: 'newPassword' }
  | { name: 'words'; words: string[]; context: WordsContext }
  | { name: 'library' }
  | { name: 'settings'; page?: SettingsPage; at?: string }
  | ViewerRoute
  | { name: 'multi'; back: LibView }
  | { name: 'player' };

export interface ViewerRoute {
  name: 'viewer';
  items: PlayItem[];
  startKey?: string;
  title: string;
  auto: boolean;
  back: LibView;
  order?: Order;
  /** The grid tile it was opened from (openRect(id) from viewerflip.ts): the picture grows from there. */
  fromRect?: Box | null;
  /** Pictures slowly pan and zoom (Memories). */
  kenBurns?: boolean;
  /** A big title shown for a moment before the first item. */
  titleCard?: TitleCard;
  /** Speed round: pictures and GIFs only, F to favourite, summary at the end. */
  speedRound?: boolean;
  /** The slideshow is about this person (folder id): "Line up faces" uses their face. */
  person?: number | null;
  /** Opened from the library, which stays mounted (frozen) under the viewer. Set by go(). */
  overLibrary?: boolean;
  /** A folder's slideshow: its own settings and where you stopped are remembered. */
  place?: ShowPlace | null;
  /** Opened by "Random journey": on to the next one. */
  another?: () => void;
}

export interface Nav {
  app: AppState;
  go: (s: Screen) => void;
  refresh: () => Promise<AppState>;
  /** Plays something in the mini player, staying where you are (the river's middle-click). */
  mini?: (r: Omit<ViewerRoute, 'name' | 'back'>) => void;
}

const LOCK_MESSAGES: Record<LockReason, string> = {
  idle: 'Locked because the app was idle.',
  safetyNet: 'Locked by the safety net (no input for a long time).',
  systemLocked: 'Locked because Windows was locked.',
  sleep: 'Locked because the PC went to sleep.',
  minimized: 'Locked because the window was minimised.',
  panicKey: 'Locked with the panic key.',
  manual: 'Vault locked.',
};

export function App() {
  const [app, setApp] = useState<AppState | null>(null);
  const [screen, setScreen] = useState<Screen>({ name: 'start' });
  // Its messages go to the one message stack (messages.ts).
  const setToast = (text: string | null) => { if (text) say(text, /fail|couldn|can't|error|retried/i.test(text) ? 'problem' : 'note'); };
  /** "Lock while this is running?" (keepopen.ts). */
  const [lockAsk, setLockAsk] = useState(false);
  useEffect(() => {
    startKeepOpen();
    setLockAsker(() => setLockAsk(true));
    return () => setLockAsker(null);
  }, []);
  const [fatal, setFatal] = useState<string | null>(null);
  /** The viewer shrunk into the mini player (it keeps playing over the library). */
  const [mini, setMini] = useState<ViewerRoute | null>(null);
  /** The timing panel (Ctrl+Shift+Alt+T). */
  const [perfOpen, setPerfOpen] = useState(false);
  /** Whether the open vault has a password (a vault without one is "closed", not "locked"). */
  const hadPassword = useRef(true);
  /** The vault open now, or last (for what a lock cut short). */
  const vaultPath = useRef<string | null>(null);
  if (app?.session) {
    hadPassword.current = app.session.hasPassword !== false;
    vaultPath.current = app.session.path;
  }
  /** A new number for each viewer opened, so expanding the mini player keeps the same one. */
  const viewerIds = useRef(new WeakMap<ViewerRoute, number>());
  const nextViewerId = useRef(1);
  // Library tabs, each with its own back / forward through views, like a web browser.
  /** The library is mounted (maybe asleep under another screen). */
  const libraryKept = useRef(false);
  const tabs = useLibraryTabs(app?.session && !app.session.needsNewPassword ? app.session.path : null);
  const tabsRef = useRef(tabs);
  tabsRef.current = tabs;
  /** The tab the viewer (or multi-screen) was opened from: going back returns there. */
  const viewerTab = useRef<number | null>(null);
  /** An item to scroll to and highlight when the library shows again. */
  const [reveal, setReveal] = useState<{ id: number; n: number } | null>(null);
  const showItem = useCallback((id: number | null | undefined) => {
    if (id != null) setReveal({ id, n: Date.now() });
  }, []);
  const goView = tabs.navigate;
  const goBackRef = useRef<() => boolean>(() => false);
  const goForwardRef = useRef<() => boolean>(() => false);
  // The mouse's back / forward side buttons.
  const screenRef = useRef(screen);
  screenRef.current = screen;
  useEffect(() => {
    const down = (e: MouseEvent) => {
      if (e.button === 3 || e.button === 4) e.preventDefault();
    };
    // One "back" everywhere (keylayers.ts): whatever is on top steps back or closes
    // (a menu, a dialog, the viewer, the museum, settings…); else the library goes
    // back like Backspace / Alt+← (history, else the folder above).
    const up = (e: MouseEvent) => {
      if (e.button !== 3 && e.button !== 4) return;
      e.preventDefault();
      if (e.button === 3) {
        if (backTopLayer()) return;
        if (screenRef.current.name === 'library' && !screenStep('back')) goBackRef.current();
      } else if (noLayerOpen() && screenRef.current.name === 'library' && !screenStep('forward')) goForwardRef.current();
    };
    window.addEventListener('mousedown', down);
    window.addEventListener('mouseup', up);
    return () => {
      window.removeEventListener('mousedown', down);
      window.removeEventListener('mouseup', up);
    };
  }, []);
  goBackRef.current = tabs.back;
  goForwardRef.current = tabs.forward;
  useTabKeys(tabs, screen.name === 'library' && tabs.ready);

  const lookConfig = useRef<AppState['config'] | null>(null);
  // Interface size: Ctrl+plus / Ctrl+minus, Ctrl+0 or Ctrl+* resets. Remembered.
  useEffect(() => {
    let t: ReturnType<typeof setTimeout> | null = null;
    const onKey = (e: KeyboardEvent) => {
      const z = zoomKey(e);
      if (z == null) return;
      e.preventDefault();
      setZoom(z);
      if (t) clearTimeout(t);
      t = setTimeout(() => {
        saveAppConfig((c) => ({ ...c, look: { ...DEFAULT_LOOK, ...(c.look ?? {}), uiScale: z } })).then(() => refreshRef.current?.()).catch(() => {});
      }, 600);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);
  const refreshRef = useRef<(() => Promise<unknown>) | null>(null);
  const refresh = useCallback(async () => {
    const mark = configMark();
    const s = await api.getState();
    if (inTauri) startSwitches(s.config.remembered, api.switchesSet);
    // Something was changed here meanwhile: what was asked for before is older than that.
    if (!configIsNewest(mark)) s.config = currentConfig() ?? s.config;
    setApp(s);
    setPrefsConfig(s.config);
    // The face scan's Pause is remembered across restarts.
    followFaceScanPause(!!s.config.facesPaused, !!s.config.facesAway);
    applyAccent(s.config.accent);
    applyLook(s.config.look);
    lookConfig.current = s.config;
    return s;
  }, []);

  refreshRef.current = refresh;
  useEffect(() => {
    import('./selftest').then((m) => m.runSelfTestIfRequested()).catch(() => {});
    // The window is up: the built-in web engine (if used) works.
    api.engineStarted().then((m) => m && say(m, 'problem')).catch(() => {});
    tellUpdateNews();
    refresh()
      .then((s) => {
        if (s.session) setScreen(s.session.needsNewPassword ? { name: 'newPassword' } : { name: 'library' });
      })
      .catch((e) => setFatal(String(e)))
      // Once the first screen is up: the rest of the app's code in the background (the
      // library first), ready by the time the password is in (lazypart.tsx).
      .finally(() => setTimeout(preloadParts, 300));
    const stopTracking = startActivityTracking();
    const stopPanicKey = startPanicKey();
    // Ctrl+S: save everything now (changes are also saved by themselves right away).
    const onSaveKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === 's') {
        e.preventDefault();
        api.saveNow().then(() => setToast('Everything is saved.'), (err) => setToast(String(err?.message ?? err)));
      }
    };
    window.addEventListener('keydown', onSaveKey);
    // Ctrl+Shift+Alt+T: the timing panel (Ctrl+Shift+T is "reopen the last closed tab", useTabs.ts).
    const onPerfKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.altKey && e.code === 'KeyT') {
        e.preventDefault();
        e.stopImmediatePropagation();
        setPerfOpen((o) => !o);
      }
    };
    window.addEventListener('keydown', onPerfKey, true);
    // The Alt key on its own: kept from Windows everywhere, which would otherwise put the window into
    // "menu mode" (the mouse seems stuck until Alt is pressed again). Alt+F4, Alt+Tab, Alt+← still work:
    // only the Alt key itself is held back. Hold-Alt-to-enlarge in grids listens for it on its own.
    const onAltKey = (e: KeyboardEvent) => {
      if (e.key === 'Alt') e.preventDefault();
    };
    window.addEventListener('keydown', onAltKey);
    window.addEventListener('keyup', onAltKey);
    startExternalDrops();
    const unlisten = onLocked((reason) => {
      stopAllPlaying();
      clearUndo();
      if (reason !== 'manual') noteCutShort(vaultPath.current);
      if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
      setScreen((cur) => (cur.name === 'player' ? cur : { name: 'start' }));
      setMini(null);
      tabsRef.current.reset();
      viewerTab.current = null;
      clearViewMemory();
      clearPerf();
      clearFolderSamples();
      // Finished jobs' messages can name folders and people: they go with the vault.
      clearJobs();
      clearTasks();
      clearTransfer();
      dropVaultMessages();
      // Everything else that remembers something about this vault (vaultclosed.ts), and an open "Lock anyway?".
      forgetVault();
      setLockAsk(false);
      setReveal(null);
      setToast(reason === 'manual' && !hadPassword.current ? 'Vault closed.' : LOCK_MESSAGES[reason] ?? 'Vault locked.');
      refresh().catch(() => {});
    });
    return () => {
      stopTracking();
      stopPanicKey();
      window.removeEventListener('keydown', onSaveKey);
      window.removeEventListener('keydown', onPerfKey, true);
      window.removeEventListener('keydown', onAltKey);
      window.removeEventListener('keyup', onAltKey);
      unlisten.then((u) => u());
    };
  }, [refresh]);

  // Once the vault's screens are gone too (they may have noted something on their way out).
  const openVault = app?.session?.path ?? null;
  useEffect(() => (openVault == null ? undefined : () => forgetVault()), [openVault]);

  // Turning encryption off or on: progress anywhere, and a change left unfinished carries on (encryptionjob.ts).
  useEffect(() => listenForEncryption(() => void refresh()), [refresh]);
  useEffect(() => {
    if (app?.session?.converting) void continueIfNeeded(app.session);
  }, [app?.session?.path, app?.session?.converting]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => (openVault == null ? undefined : void tellPanicKey()), [openVault]);

  // Thumbnails are made in the background while a vault is open.
  const open = !!app?.session && !app.session.needsNewPassword && !app.session.name.startsWith('SelfTest');
  // All of it starts once the library has shown its first page (firstgrid.ts).
  useEffect(() => (open ? undefined : resetGrid()), [open]);
  useEffect(() => (open ? whenGridShown(startThumbnailer) : undefined), [open]);
  // Faces are found only in what the user asked to scan.
  useEffect(() => (open ? whenGridShown(startFaceScanner) : undefined), [open]);
  // The app's own analysis pass: thumbnails, fingerprints and faces of the
  // pictures it reads, each decoded once (the loops above and below only do
  // the rest).
  useEffect(() => (open ? whenGridShown(startNativeAnalyser) : undefined), [open]);
  // Small preview clips for smooth grids (Settings → Background work). Stop in the jobs ring
  // stops them only until the vault is opened next time (or the switch is turned on again).
  const [clipsStopped, setClipsStopped] = useState(false);
  useEffect(() => {
    setPreviewStopper(() => {
      setClipsStopped(true);
      say('No more preview clips are made until you open the vault next time. To switch them off for good: Settings → Background work.', 'done');
    });
    return () => setPreviewStopper(null);
  }, []);
  const liveCfg = useAppConfig();
  const cfgNow = liveCfg ?? app?.config;
  const clipsWanted = cfgNow?.makePreviews !== false;
  useEffect(() => setClipsStopped(false), [openVault, clipsWanted]);
  const makePreviews = open && clipsWanted && !clipsStopped;
  useEffect(() => (makePreviews ? whenGridShown(startPreviewMaker) : undefined), [makePreviews]);
  // Up to December 2026 that Stop switched them off for good, mostly without anybody meaning to: on again, once.
  const clipsOnAgain = open && !!cfgNow && !cfgNow.previewsOnAgain;
  useEffect(() => {
    if (!clipsOnAgain) return;
    let wasOff = false;
    saveAppConfig((c) => {
      wasOff = c.makePreviews === false;
      return { ...c, makePreviews: true, previewsOnAgain: true };
    }).then(() => {
      if (wasOff) say('Small preview clips of your videos and GIFs are made in the background again: the grid plays them instead of the originals, so it stays smooth. You can switch this off in Settings → Background work.', 'note');
    }).catch(() => {});
  }, [clipsOnAgain]);
  // Picture fingerprints for finding look-alikes (tiny, made from the thumbnails).
  useEffect(() => (open ? whenGridShown(startFingerprinter) : undefined), [open]);
  // 3D preparing that wasn't finished last time goes on.
  useEffect(() => (open ? whenGridShown(startResume3d) : undefined), [open]);
  // What the last lock cut short is said, and an import offered to go on.
  useEffect(() => (open ? whenGridShown(() => startCutShort(vaultPath.current ?? '')) : undefined), [open]);


  if (fatal) return <div className="empty"><h1>Media Vault couldn't start</h1><p className="muted">{fatal}</p></div>;
  if (!app) return <div className="app" />;

  const go = (s: Screen) => {
    // Opening something else full screen replaces the mini player; the
    // library and settings keep it.
    if (s.name !== 'library' && s.name !== 'settings') setMini(null);
    if (s.name === 'viewer' || s.name === 'multi') viewerTab.current = tabs.activeId;
    // The library stays mounted (frozen) under a viewer opened from it: same scroll, same everything.
    if (s.name === 'viewer') {
      s = { ...s, overLibrary: screen.name === 'library' };
      beginStep('Open picture', s.title);
    }
    setScreen(s);
  };
  // "More 3D settings…" in the viewer and the like open Settings on one page.
  setSettingsOpener((page, at) => go({ name: 'settings', page, at }));
  // "Open folder" in a message: the library on that folder, whatever shows now.
  setFolderOpener((id, item) => {
    if (!app.session) return;
    setMini(null);
    goView({ kind: 'folder', id });
    showItem(item);
    setScreen({ name: 'library' });
  });
  // "Show them" after an import, Statistics from the settings: the same for any page of the library.
  setViewOpener((v) => {
    if (!app.session) return;
    setMini(null);
    if (v) goView(v);
    setScreen({ name: 'library' });
  });
  // Once it has shown, the library stays there under Settings, Multi-screen and the viewer: coming back finds it
  // as you left it (scroll position, selection, cut items, Ctrl+Z), without loading anything first.
  const underneath = screen.name === 'settings' || screen.name === 'multi' || screen.name === 'player' || screen.name === 'viewer';
  const libraryShown = !!app.session && tabs.ready
    && (screen.name === 'library' || (screen.name === 'viewer' && !!screen.overLibrary) || (underneath && libraryKept.current));
  libraryKept.current = libraryShown;
  const nav: Nav = {
    app, go, refresh,
    mini: (r) => {
      viewerTab.current = tabs.activeId;
      setMini({ ...r, name: 'viewer', back: tabs.view });
    },
  };
  const viewerRoute: ViewerRoute | null = screen.name === 'viewer' ? screen : mini && app.session && (screen.name === 'library' || screen.name === 'settings') ? mini : null;
  let viewerId = 0;
  if (viewerRoute) {
    viewerId = viewerIds.current.get(viewerRoute) ?? 0;
    if (!viewerId) {
      viewerId = nextViewerId.current++;
      viewerIds.current.set(viewerRoute, viewerId);
    }
  }
  const isMini = !!viewerRoute && screen.name !== 'viewer';
  const expandMini = () => {
    if (!mini) return;
    setMini(null);
    setScreen(mini);
  };
  const withTabs = !!app.session && !app.session.needsNewPassword && tabs.ready
    && ['library', 'settings', 'viewer', 'multi'].includes(screen.name);
  return (
    <>
    <TitleBar tabs={withTabs ? tabs : null} onTab={() => {
      if (screen.name !== 'library') go({ name: 'library' });
    }} onLock={app.session ? () => requestLock() : undefined} closeOnly={app.session?.hasPassword === false}
      jobs={app.session ? { notify: app.config.notifyDone !== false } : undefined} />
    <div className="app">
      {/* Light sharpening used after smoothing pictures (Settings → Viewer). */}
      <svg width="0" height="0" style={{ position: 'absolute' }} aria-hidden="true">
        <filter id="mv-sharpen" colorInterpolationFilters="sRGB">
          <feConvolveMatrix order="3" preserveAlpha="true" kernelMatrix="0 -0.35 0 -0.35 2.4 -0.35 0 -0.35 0" />
        </filter>
      </svg>
      <SaveGuard app={app} refresh={refresh} />
      <CloseWhileRunning open={!!app.session} />
      {screen.name === 'start' && <Start nav={nav} select={screen.select} />}
      {screen.name === 'create' && <CreateVault nav={nav} />}
      {screen.name === 'recover' && <Recover nav={nav} path={screen.path} takeOver={screen.takeOver} />}
      {screen.name === 'newPassword' && <NewPassword nav={nav} />}
      {screen.name === 'words' && <RecoveryWords nav={nav} words={screen.words} context={screen.context} />}
      {libraryShown && (
        <Library nav={nav} view={tabs.view} setView={goView} refine={tabs.refine} frozen={screen.name !== 'library'} covered={screen.name !== 'library' && screen.name !== 'viewer'}
          history={{ back: tabs.back, forward: tabs.forward, canBack: tabs.canBack, canForward: tabs.canForward }}
          reveal={reveal} tabs={{ open: (v) => tabs.open(v) }} />
      )}
      {screen.name === 'settings' && <Settings nav={nav} page={screen.page} at={screen.at} />}
      {viewerRoute && (
        <MiniFrame key={viewerId} mini={isMini} onExpand={expandMini}>
          <ErrorBoundary name="the viewer" onError={() => {
            // The viewer failed while drawing: back to where it was opened from.
            setMini(null);
            setScreen(app.session ? { name: 'library' } : { name: 'start' });
          }}>
          <Viewer nav={nav} items={viewerRoute.items} startKey={viewerRoute.startKey} title={viewerRoute.title} auto={viewerRoute.auto} order={viewerRoute.order}
            fromRect={viewerRoute.fromRect} kenBurns={viewerRoute.kenBurns} titleCard={viewerRoute.titleCard} speedRound={viewerRoute.speedRound}
            person={viewerRoute.person}
            place={viewerRoute.place} another={viewerRoute.another}
            mini={isMini}
            onBack={(last, close) => {
              setMini(null);
              // Back to the view it was opened from. When that is the library still
              // under the viewer, nothing reloads: its tile is brought into view and
              // selected, and the picture shrinks back into it.
              const same = !!viewerRoute.overLibrary && screen.name === 'viewer' && libraryShown
                && (viewerTab.current == null || viewerTab.current === tabs.activeId) && viewKey(viewerRoute.back) === viewKey(tabs.view);
              if (same) {
                const to = revealTile(last?.itemId);
                if (close) playClose(close.snap, close.from, to);
              } else {
                if (close) playClose(close.snap, close.from, null);
                tabs.returnTo(viewerTab.current, viewerRoute.back);
                showItem(last?.itemId);
              }
              setScreen(app.session ? { name: 'library' } : { name: 'start' });
            }}
            onShowFolder={(it) => {
              setMini(null);
              goView({ kind: 'folder', id: it.folderId });
              showItem(it.itemId);
              setScreen({ name: 'library' });
            }}
            onShowPerson={app.session ? (person) => {
              setMini(null);
              goView({ kind: 'search', tags: [], names: [], people: [person] });
              setScreen({ name: 'library' });
            } : undefined}
            onOpenPerson={app.session ? (person) => tabs.open({ kind: 'search', tags: [], names: [], people: [person] }, true) : undefined}
            onMinimize={app.session && !viewerRoute.speedRound ? () => {
              // Keep this viewer (same object, same component) and show the library under it.
              setMini(viewerRoute);
              tabs.returnTo(viewerTab.current, viewerRoute.back);
              setScreen({ name: 'library' });
            } : undefined}
            onExpand={expandMini}
            onCloseMini={() => setMini(null)} />
          </ErrorBoundary>
        </MiniFrame>
      )}
      {screen.name === 'multi' && app.session && (
        <MultiScreen nav={nav} vault from={screen.back} onShowFolder={(folder, item) => {
          goView({ kind: 'folder', id: folder });
          showItem(item);
          setScreen({ name: 'library' });
        }} onBack={() => { tabs.returnTo(viewerTab.current, screen.back); setScreen({ name: 'library' }); }} />
      )}
      {screen.name === 'player' && (
        <MultiScreen nav={nav} vault={false} onBack={() => setScreen(app.session ? { name: 'library' } : { name: 'start' })} />
      )}
      {perfOpen && <PerfPanel onClose={() => setPerfOpen(false)} />}
      {lockAsk && <LockWhileRunning onClose={() => setLockAsk(false)} />}
      <TransferFailures />
      <MessageStack />
    </div>
    </>
  );
}
