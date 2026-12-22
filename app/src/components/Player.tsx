// One player for pictures, GIFs / animated WebP, videos, text and PDF. Used
// by the full viewer, each multi-screen panel, and the player outside the vault.
//
// Mouse: wheel = next / previous (scrolls inside text and PDF; moves around a zoomed picture), Ctrl+wheel =
// zoom, double-click = 2x there and back, drag = draw a rectangle (click inside it to zoom to it, outside to
// dismiss); zoomed in, drag moves the picture (Shift+drag draws the rectangle; right-drag moves too).
// 0 = as it fits, 1 = real size, ↑/↓ = volume (videos and music), [ ] = speed (videos),
// F = favourite, F11 = full screen.
// Videos: ←/→ jump (Shift = bigger jump), Ctrl+←/→ one frame, Ctrl+Space /
// Shift+Space next / previous item, A/B/X loop, K bookmark, S save frame.
// R / Shift+R rotate right / left (still pictures: in the picture editor, E;
// GIFs and videos: only how it shows, until "Save rotation"). Dragging sideways
// beside the picture (or in the wide strips at the far left and right) goes to
// the previous / next item; a click in those strips too (swipe.ts).

import { bytesOfBlob } from '../wholepicture';
import { getSwitch, setSwitch } from '../switches';
import { GifBar } from './GifBar';
import { errText } from '../text';
import { repeatName } from '../words';
import { say } from '../messages';
import { savedNextTo } from '../vieweractions';
import { videoInto } from '../videopool';
import { useHidden } from './gridmedia';
import { useCallback, useEffect, useImperativeHandle, useMemo, useRef, useState, useSyncExternalStore, type ComponentProps, type ReactNode, type Ref } from 'react';
import { anythingPlaying, setPlaying as reportPlaying } from '../activity';
import { copyName, isPhoneOriginal, typeBadge } from '../phoneoriginal';
import { extOfName, savedVolume, saveVolume, storedOnly } from '../kinds';
import { AudioView, FileView } from './StoredItems';
import { api, previewUrl, type Bookmark, type FaceBox, type SavedCopy, type ViewerSettings } from '../api';
import { beatStatusText, useBeatSync, type BeatLive } from '../beats';
import { clampZoom, isZoomed, MAX_ZOOM, NO_ZOOM, realScale, zoomBy, zoomPercent, zoomTo, zoomToRect } from '../viewerzoom';
import { clipBox, cssFit, type Box } from '../flip';
import { BlurBackdrop } from './BlurBackdrop';
import { lookMenuItems, MediaLooks } from './MediaLooks';
import { echoLook, lookArea, mirrorLook } from '../looks';
import { askFaceScan, kickFaceScanner } from '../ml/facescan';
import { onFacesPutBack, undoable } from '../facesaid';
import { viewerIsOpen } from '../modelsrest';
import { saveWay, turn, turnBox, turnedRect, turnedSize, turnedStyle, turnLabel, type Quarter } from '../rotation';
import { RotateNote, saveRotation, savedText } from '../rotatesave';
import { isRedoKey, peekUndo, pushUndo, redoLast, redoText, undoLast, type UndoEntry } from '../undo';
import { facesAt, kenBurnsPath, resumeStart, resumeValue, speedKey, volumeStep, withMade } from '../viewerlogic';
import { noteResume } from '../resumebus';
import { captureVideoFrame, derivedName } from '../clips';
import { formatTime, fromItem, kickThumbnails, noteItemsChanged, type PlayItem } from '../media';
import { ORDERS, Playlist, type Order, type Repeat } from '../playlist';
import { gifShowMs, SPEEDS, stayMs, stepSpeed, type PlaybackSettings } from '../presets';
import { beatFilled, clockFrac, gifSegments, newClock, remainingWait, videoFrac, type RingInfo } from '../slidering';
import { SlideRing } from './SlideRing';
import { rememberSound, saveViewerPrefs, setFaceBoxes, unmuteVolume, useViewerPrefs } from '../prefs';
import { ConfirmDialog, ContextMenu, Dropdown, type MenuItem } from './Dialogs';
import { FaceLayer } from './FaceBoxes';
import { visibleFaces } from '../poorfaces';
import { PdfView, TextView } from './DocViews';
import { ImageStage, type ImageInfo, type ImageStageHandle } from './ImageStage';
import { preloadPictures, viewerOpened, warmVideos } from '../picturecache';
import { useFaceAlign } from './FaceAlign';
// 3D photos (begin)
import { depthAhead, depthPack, depthSetup, frameFeed, knownDepth, motionChoice, NO_DEPTH_PACK, pickAhead } from '../depth';
import { effectAmount, NEED_OUTLINE, NO_SUBJECT_PACK, subjectAhead, subjectOf, subjectPack } from '../subject';
import { aheadCount, edgesStrength } from '../layers';
import { notePictures } from '../derived';
import { layersAhead, startIdlePrepare } from '../prepare';
import { inpaintChoice, inpaintPack, noFillText } from '../inpaint';
import { packText } from '../packs';
import { subjectPng } from '../plate';
import { lazyPart } from '../lazypart';
import { beginStep, endStep, stepRunning } from '../perf';
import { setVideoPlaying } from '../bgpace';
import { onLayersChange, topLayer } from '../keylayers';
// The 3D picture and the upscale comparison (both WebGL) load when first used.
const Depth3D = lazyPart(() => import('./Depth3D').then((m) => m.Depth3D));
import type { PictureLooks } from './Depth3D';
import { Splat3D } from './Splat3D';
import { NO_SHARP, sceneFor, sharpPack } from '../splat';
import { autoStrength, smartMove } from '../smart3d';
import { wiggleOptions } from '../depthlook';
import { wiggleGif, wiggleGifSize } from '../wiggle';
const UpscaleCompare = lazyPart(() => import('./UpscaleCompare').then((m) => m.UpscaleCompare));
// 3D photos (end)
import {
  BookmarkIcon, BrokenIcon, CameraIcon, CloseIcon, ExpandIcon, FrameBackIcon, FrameNextIcon, FullscreenIcon, GifIcon, HeartIcon, HelpIcon, LoopIcon,
  InfoIcon, MiniPlayerIcon, MuteIcon, NextIcon,
  PauseIcon, PlayIcon, PrevIcon, RepeatIcon, RotateIcon, ShuffleIcon, SoundIcon,
  OrbitIcon,
  SubjectPngIcon,
  SideChevronIcon, EditPictureIcon, Mp4Icon,
} from './Icons';
import { BestFramesDialog, BestFramesIcon } from './BestFrames';
import { ShortcutsDialog } from './Shortcuts';
import { DepthSettingsDialog } from './DepthSettings';
import { SETTINGS_3D, WORDS_3D as W, type Words } from '../threedwords';
import { InfoPanel, infoPanelWasOpen, rememberInfoPanel } from './InfoPanel';
import { TagWindow } from './TagWindow';
import { ComesUp, HOW_OFTEN, howOften } from '../howoften';
import { useUpscale } from './Upscale';
import { BookmarksPanel, GifMakerDialog, Mp4CutDialog, PositionBar, preciseTime, ScalingMenu } from './VideoTools';
import { ImageEditor } from './ImageEditor';
import { useItemTransition } from './ItemTransition';
import { BeatHit } from './BeatHit';
import { useSpeedRamp } from '../speedrampHook';
import { pickEffect, transitionMs, type Effect } from '../transitions';
import { edgeZoneAt, followPx, isSideways, onPicture, swipeEnd, DRAG_START, type Side } from '../swipe';
import { libraryItemMenu, trashFromViewer } from '../itemmenu';
import { aboutTime, prep3dOf, stopPrepare3dOf, usePrep3d } from '../video3d';
import { allPrepared, findTrack, onTrackChange, trackChanged, trackLook, type TrackIndex, type Video3dChoices } from '../track3d';
import { Prepare3DDialog } from './Prepare3D';
import { VIEWED_MS } from '../viewed';
import { notePdfPage } from '../pdfpages';

export interface PlayerHandle {
  setPaused: (paused: boolean) => void;
  isPaused: () => boolean;
  next: () => void;
  prev: () => void;
  toggleMute: () => void;
  /** The F key: the current item becomes a favourite, or stops being one. */
  favourite: () => void;
  /** Where the current picture / video is drawn on screen (null if unknown). */
  mediaRect: () => Box | null;
  /** Something was undone outside this player: hearts and weights show as they are now. */
  undone: () => void;
  /** Back to the first item of the order. */
  restart: () => void;
}

export interface PlayerProps {
  items: PlayItem[];
  startKey?: string;
  settings: PlaybackSettings;
  onSettings: (s: PlaybackSettings) => void;
  /** Start with the slideshow running (otherwise it starts when asked). */
  autoSlideshow?: boolean;
  /** Multi-screen master volume / mute, multiplied with this player's own. */
  masterVolume?: number;
  masterMuted?: boolean;
  compact?: boolean;
  /** Media only, no controls (shaped multi-screen panels bring their own). */
  bare?: boolean;
  /** Clean full screen: no UI unless `controlsOnMouse`. */
  clean?: boolean;
  controlsOnMouse?: boolean;
  /** Listen to keyboard shortcuts (the focused player only). */
  keys?: boolean;
  /** Whether the keys are the player's right now (nothing open over it: keylayers.ts). */
  keysMine?: () => boolean;
  activityId: string;
  title?: ReactNode;
  topRight?: ReactNode;
  panelExtra?: ReactNode;
  /**
   * With Fit or Original size: where the media may go inside the player (px,
   * from its top left) for a media of this width / height — e.g. the biggest
   * rectangle inside a round multi-screen panel. Null or absent: the whole player.
   */
  fitArea?: (aspect: number) => { x: number; y: number; w: number; h: number } | null;
  onFavourite?: (item: PlayItem, on: boolean) => Promise<void> | void;
  /** `was`: the weight before (for undo). */
  onWeight?: (item: PlayItem, weight: number, was: number) => Promise<void> | void;
  onFullscreen?: () => void;
  onClose?: () => void;
  /** Ctrl+Z undoes anything, the same as in the library (the full viewer of the vault); otherwise only what was saved here. */
  undoAll?: boolean;
  /** Extra line under the file name (e.g. its folder, as a link). */
  subtitle?: (item: PlayItem) => React.ReactNode;
  /** The item's folder for the info panel (e.g. its name, as a link). */
  folderOf?: (item: PlayItem) => React.ReactNode;
  onCurrent?: (item: PlayItem | null) => void;
  /** An item was deleted here (or came back with an undo: `gone` false). */
  onGone?: (item: PlayItem, gone: boolean) => void;
  /** While the slideshow runs: each item it shows; null when it has reached the end (repeat off). */
  onSlideshowAt?: (item: PlayItem | null) => void;
  /** Paused, or playing again (by its own buttons too). */
  onPaused?: () => void;
  /** Shrink into the mini player (button and M). */
  onMinimize?: () => void;
  /** Shown as the small floating mini player, with its own little controls. */
  mini?: { onExpand: () => void; onClose: () => void };
  /** Pictures slowly pan and zoom during the slideshow (also a slideshow setting). */
  kenBurns?: boolean;
  /** Wait (like paused), e.g. while a title card shows. */
  hold?: boolean;
  /** A known face was clicked: show everything of that person (folder id). */
  onShowPerson?: (folderId: number) => void;
  /** Opens a person in a new tab behind this one (middle-click on a face). */
  onOpenPerson?: (folderId: number) => void;
  /** The slideshow is about this person (folder id): "Line up faces" uses their face. */
  person?: number | null;
  ref?: Ref<PlayerHandle>;
}

/** A picture that never gets on screen can't hold a slideshow longer than this (ms). */
const SHOW_WAIT_MS = 10_000;
/** The very first press of F in this window's memory (F was full screen before). */
function firstFavouriteKey(): boolean {
  try {
    if (getSwitch('mv-f-is-favourite')) return false;
    setSwitch('mv-f-is-favourite', '1');
    return true;
  } catch {
    return false;
  }
}
/** This soon after the slideshow moved on by itself, F and Delete still mean the item before (ms). */
const JUST_MS = 400;
/** A dialog or menu is open over the player. (The slideshow's own settings don't count: you watch what they do.) */
const askedOver = () => {
  const top = topLayer();
  return !!top?.modal && top.name !== 'dialog: Slideshow settings';
};
/** From `n` on, past the originals the window can't show (HEIC, MOV…; their viewable copy comes by itself). Null: the end. */
function skipOriginals(p: Playlist<PlayItem>, n: PlayItem | null): PlayItem | null {
  for (let k = p.length; n && k > 0 && n.itemId != null && isPhoneOriginal(n); k--) n = p.next(true);
  return n;
}
/** The video a tool was opened for, as it was then: what is made is always made from that one. */
interface VideoAsk { item: PlayItem; id: number; at: number; dur: number; loop: { a: number | null; b: number | null }; width: number; rot: Quarter }
const NO_LOOP = { a: null, b: null } as { a: number | null; b: number | null };

/** SHARP is switched on but not there: said once, not on every picture. */
let toldNoSharp = false;

/** The loudness of the music, drawn on its own (it changes ten times a second). */
function BeatMeter({ live }: { live: BeatLive }) {
  const bar = useRef<HTMLSpanElement>(null);
  useEffect(() => {
    const draw = () => {
      if (bar.current) bar.current.style.transform = `scaleY(${Math.max(0.08, Math.min(1, live.level))})`;
    };
    draw();
    return live.on(draw);
  }, [live]);
  return <span className="beat-meter" aria-hidden="true"><span ref={bar} /></span>;
}

export function Player(props: PlayerProps) {
  const { settings: s, onSettings } = props;
  const prefs = useViewerPrefs();
  const listRef = useRef<Playlist<PlayItem> | null>(null);
  const [cur, setCur] = useState<PlayItem | null>(null);
  const [again, setAgain] = useState(0); // bumps when the same item stays for another turn (its time starts over)
  const [paused, setPaused] = useState(false);
  const [slideshow, setSlideshow] = useState(!!props.autoSlideshow);
  /** Bumps when the only song there is plays again. */
  const [audioAgain, setAudioAgain] = useState(0);
  const [overrides, setOverrides] = useState<Record<string, Partial<PlayItem>>>({});
  const [failedHere, setFailed] = useState(false);
  /** Why a picture can't be shown, when that is known. */
  const failedWhy = useRef<string | null>(null);
  const [imgInfo, setImgInfo] = useState<ImageInfo | null>(null);
  // A GIF's frame changes many times a second: kept outside React state (only the frame bar
  // draws again, not the whole viewer); the frame count is state (it changes once per GIF).
  const gifAt = useRef(0);
  const gifSubs = useRef(new Set<() => void>());
  const [gifCount, setGifCount] = useState(0);
  const gifFrame = { get index() { return gifAt.current; }, count: gifCount };
  const setGifFrame = (f: { index: number; count: number }) => {
    gifAt.current = f.index;
    gifSubs.current.forEach((cb) => cb());
    if (f.count !== gifCount) setGifCount(f.count);
  };
  const [time, setTime] = useState({ at: 0, dur: 0 });
  const [controls, setControls] = useState(true);
  const videoRef = useRef<HTMLVideoElement>(null);
  const videoHere = useMemo(() => videoInto(videoRef), []);
  const imgRef = useRef<ImageStageHandle>(null);
  const rootRef = useRef<HTMLDivElement>(null);
  const hideTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const videoStart = useRef(0);
  const frameDur = useRef(0);
  const wasPaused = useRef(false);
  const stageRef = useRef<HTMLDivElement>(null);
  const [zoom, setZoom] = useState(NO_ZOOM);
  const [docZoom, setDocZoom] = useState(1);
  const [rect, setRect] = useState<{ x: number; y: number; w: number; h: number } | null>(null);
  const [drawing, setDrawing] = useState<{ x: number; y: number; w: number; h: number } | null>(null);
  const [loop, setLoop] = useState(NO_LOOP);
  const [bookmarks, setBookmarks] = useState<Bookmark[]>([]);
  const [bmOpen, setBmOpen] = useState(false);
  const [bmFocus, setBmFocus] = useState<number | null>(null);
  const [gifMaker, setGifMaker] = useState<VideoAsk | null>(null);
  const [mp4Cut, setMp4Cut] = useState<VideoAsk | null>(null);
  /** The picture editor is open for this picture (started turned this many quarter turns). */
  const [editing, setEditing] = useState<{ quarter: Quarter; item: PlayItem } | null>(null);
  /** The edge zone under the mouse (its arrow shows). */
  const [edgeHover, setEdgeHover] = useState<Side | null>(null);
  /** The item that has been drawn (the next transition waits for it). */
  const [shownKey, setShownKey] = useState<string | null>(null);
  const [bestFrames, setBestFrames] = useState<VideoAsk | null>(null);
  const [help, setHelp] = useState(false);
  /** A short message on the picture; `made`: things just saved, which it offers to open. */
  const [flash, setFlashNow] = useState<{ text: string; made?: { ids: number[]; from: string } } | null>(null);
  const setFlash = useCallback((text: string | null) => setFlashNow(text ? { text } : null), []);
  const lastWheel = useRef(0);
  const lastWheelStep = useRef(0);
  const wheelAcc = useRef(0);
  const zoomed = isZoomed(zoom);
  /** Bigger than it fits: there is something to move around in. */
  const zoomedIn = zoom.s > 1.001;
  // Out of sight (minimised…): pictures wait, so nothing is opened, counted as viewed or moved on
  // that nobody sees. Videos and music go on (you may be listening).
  const hidden = useHidden();
  /** Typing in the info panel: the slideshow waits. */
  const [typing, setTyping] = useState(false);
  /** The tag window (T), for this item (the slideshow waits here too). */
  const [tagging, setTagging] = useState<{ ids: number[]; name: string } | null>(null);
  // While you're saying who a face is, the shown faces stay.
  const [faceAsking, setFaceAsking] = useState(false);
  // A question, a window or a menu is about the item it was opened for: the slideshow waits for it.
  const asked = useSyncExternalStore(onLayersChange, askedOver) && !!props.keys && !props.mini;
  const halted = paused || !!props.hold || (slideshow && (typing || !!tagging || faceAsking || bmOpen || asked)) || (hidden && !!cur && cur.kind !== 'video' && cur.kind !== 'audio');
  const mini = !!props.mini;
  const [vidSize, setVidSize] = useState<{ w: number; h: number } | null>(null);
  const [stageWH, setStageWH] = useState({ w: 0, h: 0 });
  const [resumed, setResumed] = useState<number | null>(null);
  const [faces, setFaces] = useState<FaceBox[]>([]);
  const [faceFlash, setFaceFlash] = useState(false);
  const [faceReload, setFaceReload] = useState(0);
  // "Show 'not important' faces too" (to fix one marked by mistake). Remembered.
  const hiddenFaces = prefs.hiddenFaces === true;
  const setHiddenFaces = (on: boolean) => saveViewerPrefs({ hiddenFaces: on });
  // "Show poor faces too" (too small, blurry or turned; dimmed). Remembered.
  const poorFaces = prefs.poorFaces === true;
  const [resetAsk, setResetAsk] = useState<{ id: number; what: string } | null>(null);
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  const panMoved = useRef(false);
  const kbRef = useRef<HTMLDivElement>(null);
  const kbAnim = useRef<Animation | null>(null);
  const scanToken = useRef(0);
  // Turned in the viewer (clockwise quarter turns); back to 0 on the next item.
  const [rot, setRot] = useState<Quarter>(0);
  const [rotSaving, setRotSaving] = useState(false);
  const lastTurn = useRef<UndoEntry | null>(null);
  // The info panel (I): open as it was left last time (the full viewer only).
  const infoAllowed = !!props.keys && !props.compact && !props.bare && !props.mini;
  const [infoOpen, setInfoOpen] = useState(() => infoAllowed && infoPanelWasOpen());
  /** Bumped when the item may have changed (an undo): the panel reads it again. */
  const [infoReload, setInfoReload] = useState(0);
  /** Tags or a note changed here: the info panel reads them again, and the library loads again when the viewer closes. */
  const itemEdited = () => {
    setInfoReload((n) => n + 1);
    noteItemsChanged();
  };
  const toggleInfo = () => {
    const on = !infoOpen;
    setInfoOpen(on);
    rememberInfoPanel(on);
  };

  const item = cur ? { ...cur, ...overrides[cur.key] } : null;
  const isVideo = item?.kind === 'video';
  const isGif = item?.kind === 'gif';
  const isPicture = item?.kind === 'image' || isGif;
  // Music plays in its own little player (StoredItems.tsx); other files only show what they are.
  const isAudio = item?.kind === 'audio';
  const inVault = item?.itemId != null;
  // An original from the phone the window can't show (HEIC, MOV…): never tried, it counts as
  // "can't be shown" (the slideshow moves on); its playable copy can be opened instead.
  const phoneOrig = !!item && inVault && isPhoneOriginal(item);
  const failed = failedHere || phoneOrig;
  // Its playable copy: undefined while asking, null when there is none.
  const [phoneCopy, setPhoneCopy] = useState<number | null | undefined>(undefined);
  const phoneOrigId = phoneOrig && item ? item.itemId : null;
  useEffect(() => {
    setPhoneCopy(undefined);
    if (phoneOrigId == null) return;
    let live = true;
    api.playableCopy(phoneOrigId).then((c) => live && setPhoneCopy(c ?? null), () => live && setPhoneCopy(null));
    return () => {
      live = false;
    };
  }, [phoneOrigId]);

  // Build the play order whenever the item list changes.
  useEffect(() => {
    madeHere.current = [];
    const first = !listRef.current && !props.startKey;
    const p = new Playlist(props.items, s.order, s.repeat, props.startKey ?? listRef.current?.current()?.key);
    if (first && slideshow) skipOriginals(p, p.current());
    listRef.current = p;
    setCur(p.current());
    setFailed(false);
  }, [props.items]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    const p = listRef.current;
    if (!p) return;
    if (p.orderName !== s.order) {
      p.setOrder(s.order);
      setCur(p.current());
    }
    p.repeat = s.repeat;
  }, [s.order, s.repeat]);

  useEffect(() => props.onPaused?.(), [paused]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => props.onCurrent?.(item), [item?.key]); // eslint-disable-line react-hooks/exhaustive-deps
  const slideshowAt = useRef(props.onSlideshowAt);
  slideshowAt.current = props.onSlideshowAt;
  useEffect(() => {
    if (slideshow && item) slideshowAt.current?.(item);
  }, [item?.key, slideshow]); // eslint-disable-line react-hooks/exhaustive-deps

  // A new item starts unzoomed, without a loop.
  useEffect(() => {
    setZoom(NO_ZOOM);
    setRect(null);
    setDrawing(null);
    setLoop(NO_LOOP);
    setImgInfo(null);
    setGifFrame({ index: 0, count: 0 });
    setBmOpen(false);
    frameDur.current = 0;
    setVidSize(null);
    setResumed(null);
    setFaces([]);
    setFaceFlash(false);
    setMenu(null);
    setRot(0);
    scanToken.current += 1;
    // Pausing one video (or stepping through it, or a window that paused it) doesn't pause the next
    // one. A slideshow you paused stays paused.
    if (!slideshow) setPaused(false);
  }, [item?.key]); // eslint-disable-line react-hooks/exhaustive-deps

  // Counts as viewed after a couple of seconds on screen (main viewer only).
  useEffect(() => {
    if (!props.keys || item?.itemId == null || hidden) return;
    const id = item.itemId;
    const t = setTimeout(() => api.markViewed(id).catch(() => {}), VIEWED_MS);
    return () => clearTimeout(t);
  }, [item?.key, props.keys, hidden]); // eslint-disable-line react-hooks/exhaustive-deps

  // Bookmarks of the current video.
  const loadBookmarks = useCallback(() => {
    if (!isVideo || item?.itemId == null || props.compact) return setBookmarks([]);
    api.bookmarks(item.itemId).then(setBookmarks).catch(() => setBookmarks([]));
  }, [item?.key, isVideo, props.compact]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(loadBookmarks, [loadBookmarks]);

  useEffect(() => {
    if (!flash) return;
    const t = setTimeout(() => setFlashNow(null), flash.made ? 8000 : 2600);
    return () => clearTimeout(t);
  }, [flash]);
  /** Something was saved in the vault from the item on screen: "Open it" (only here in the full viewer). */
  const flashMade = (text: string, ids: number[] = []) =>
    setFlashNow({ text, made: infoAllowed && ids.length && cur ? { ids, from: cur.key } : undefined });

  /** Which way you are going through the items (what to decode ahead of time). */
  const travel = useRef<'next' | 'prev'>('next');
  const beatMark = useRef<() => void>(() => {});
  const alignSnap = useRef<() => void>(() => {});
  /** Starts the transition to the next item (set further down, where its settings are known). */
  const txStart = useRef<(dir: 'next' | 'prev', how?: { effect: Effect; fromPx: number }) => void>(() => {});
  // Delete (vault items): to the trash, the same way as in the library (undoable), and on to the next one.
  const gone = useRef(new Set<string>());
  /** How many were deleted here (the "N of total" count and the edges leave them out). */
  const [goneCount, setGoneCount] = useState(0);
  /** Deletes still on their way (the same one is never sent twice; an undo waits for them). */
  const deleting = useRef(new Map<string, Promise<void>>());
  /** The list without what was deleted here. */
  const notGone = () => allItems().filter((x) => !gone.current.has(x.key));
  /** Opened with "Open it": made from something in the list, and in it from then on, right after that. */
  const madeHere = useRef<{ item: PlayItem; after: string }[]>([]);
  const allItems = () => withMade(props.items, madeHere.current);
  const openMade = async (ids: number[], from: string) => {
    const list = (await api.itemsByIds(ids).catch(() => [])).map(fromItem);
    const p = listRef.current;
    if (!p) return;
    if (!list.length) return setFlash('It isn’t there any more');
    let after = from;
    for (const it of list) {
      const there = allItems().some((x) => x.key === it.key);
      if (!there) madeHere.current.push({ item: it, after });
      // (Taken away by an undo and brought back by a redo: in the list again.)
      if (gone.current.delete(it.key) || !there) p.insert(it.key, notGone(), false);
      after = it.key;
    }
    setGoneCount(gone.current.size);
    setFailed(false);
    setCur(p.jump(list[0].key));
  };
  /** It leaves the list; the next one shows if it was on screen. */
  const takeOut = (p: Playlist<PlayItem>, key: string) => {
    const shown = p.current()?.key === key;
    gone.current.add(key);
    const now = p.remove(key);
    setGoneCount(gone.current.size);
    if (!p.length) return props.onClose?.();
    if (!shown) return;
    setFailed(false);
    setCur(now);
  };
  /** Just after the slideshow moved on by itself (or while the next one isn't drawn yet): the item you were still looking at. */
  const autoMove = useRef<{ from: PlayItem; to: string; shownAt: number | null } | null>(null);
  const justLeft = (): PlayItem | null => {
    const a = autoMove.current;
    if (!a || a.to !== cur?.key || (a.shownAt != null && performance.now() - a.shownAt > JUST_MS)) return null;
    return a.from;
  };
  const deleteCurrent = (c = listRef.current?.current()) => {
    const p = listRef.current;
    if (!p || !c || c.itemId == null || deleting.current.has(c.key) || gone.current.has(c.key)) return;
    let after: string | null | undefined;
    let wasShown = false;
    // On to the next one as soon as it is sure that it goes, not once the library has finished.
    const moveOn = () => {
      if (after !== undefined || listRef.current !== p) return;
      wasShown = p.current()?.key === c.key;
      takeOut(p, c.key);
      after = p.current()?.key ?? null;
    };
    const run = trashFromViewer(c.itemId, moveOn).then((ok) => {
      if (!ok) return;
      moveOn();
      props.onGone?.(c, true);
      setFlash(`Moved “${c.name}” to the trash · Ctrl+Z ${props.undoAll ? '' : 'in the library '}undoes it`);
    }, (e) => {
      // Not deleted: back in its place (and on screen again, unless you have gone on meanwhile).
      if (after !== undefined && listRef.current === p && gone.current.delete(c.key)) {
        setGoneCount(gone.current.size);
        setCur(p.insert(c.key, notGone(), wasShown && (p.current()?.key ?? null) === after));
      }
      say(`Couldn't delete “${c.name}”: ${errText(e)}`, 'problem');
    }).finally(() => deleting.current.delete(c.key));
    deleting.current.set(c.key, run);
  };
  const go = useCallback((dir: 'next' | 'prev', auto = false, how?: { effect: Effect; fromPx: number }) => {
    const p = listRef.current;
    if (!p) return;
    const was = p.current();
    const before = was?.key;
    travel.current = dir;
    let n = dir === 'next' ? p.next(auto) : p.prev();
    if (auto && n && n.key !== before) {
      n = skipOriginals(p, n);
      if (!n && before) p.jump(before); // (only such originals were left: what shows stays)
    }
    if (n === null) {
      // The end of the list (or its start) with repeat off: what shows stays.
      if (auto) {
        setSlideshow(false);
        slideshowAt.current?.(null);
        // A video or song that played to its end stands still: one press plays it again.
        if (was?.kind === 'audio' || videoRef.current?.ended) setPaused(true);
      } else if (before) setFlash(dir === 'next' ? 'This is the last one (repeat is off)' : 'This is the first one');
      return;
    }
    beatMark.current();
    if (n.key !== before) {
      autoMove.current = auto && was ? { from: was, to: n.key, shownAt: null } : null;
      alignSnap.current();
      txStart.current(dir, how);
    }
    setFailed(false);
    if (n.key === before) {
      // The only one there is: a picture or GIF just stays for another turn (no blink), videos and music play again.
      setAgain((t) => t + 1);
      vh.current.again();
    }
    setCur(n);
  }, []);

  // "Repeat this one" (or repeat one): the current item stays; videos and GIFs loop and
  // nothing (timer, video limit, beat) moves on by itself. Skipping by hand still works.
  const keepOne = s.repeatThis === true || s.repeat === 'one';

  // Beat sync: with music playing on the computer, the slideshow moves on with
  // the beat (videos too); when it's quiet the normal timing takes over.
  const beatOn = slideshow && !halted && s.beatSync && !keepOne;
  // "Speed ramp" (videos: slow-mo and fast in waves) and "Beat drop" (move on at once with a flash and a zoom punch).
  const rampHit = useSpeedRamp(videoRef, !!s.speedRamp, s.speed, !halted && isVideo);
  const [hitN, setHitN] = useState(0);
  const beat = useBeatSync({ enabled: beatOn, everyBeats: s.beatEvery, minSeconds: s.beatMinSeconds, onAdvance: () => go('next', true),
    montage: !!s.beatMontage, drop: !!s.beatDrop, onDrop: () => { go('next', true); setHitN((n) => n + 1); },
    onBeat: (b, now, isDrop) => rampHit(b.strength, now, isDrop) });
  beatMark.current = beat.markAdvanced;
  const beatDriving = beatOn && !beat.silent && !zoomed;
  const slideClock = useRef(newClock()); // time to next slide

  /** A picture or GIF that has been drawn (everything else shows by itself). */
  const onScreen = !isPicture || failed || (!!imgInfo && shownKey === item?.key);
  // Pictures and GIFs advance on a timer while the slideshow runs.
  useEffect(() => {
    if (!item || !slideshow || halted || zoomed) return;
    if (beatDriving && !failed) return;
    if (keepOne && !failed) return;
    if (!onScreen) {
      // Not drawn yet (a big photo, a busy library): its time starts once it is on screen.
      const t = setTimeout(() => go('next', true), SHOW_WAIT_MS);
      return () => clearTimeout(t);
    }
    let ms = 0;
    if (failed) ms = 1500;
    else if (item.kind === 'image' || item.kind === 'text' || item.kind === 'pdf' || item.kind === 'file') ms = s.imageSeconds * 1000;
    else if (item.kind === 'gif') {
      if (!imgInfo) return;
      ms = gifShowMs(s, imgInfo.loopMs);
    } else return;
    // ---- time to next slide (begin): the time already shown carries over a pause ----
    const c = slideClock.current;
    const key = `${item.key}:${again}`;
    if (c.key !== key) Object.assign(c, newClock(), { key });
    c.ms = ms;
    c.segments = item.kind === 'gif' && !failed && imgInfo ? gifSegments(s, imgInfo.loopMs) : 1;
    c.since = performance.now();
    const t = setTimeout(() => go('next', true), remainingWait(c));
    return () => {
      clearTimeout(t);
      if (c.since != null) c.used += performance.now() - c.since;
      c.since = null;
    };
    // ---- time to next slide (end) ----
  }, [item?.key, again, slideshow, halted, zoomed, failed, onScreen, imgInfo, s.imageSeconds, s.gifLoops, s.gifMaxSeconds, go, beatDriving, keepOne]); // eslint-disable-line react-hooks/exhaustive-deps

  // Very short video stays (under 2 s, down to 0.1 s): checked often, not only when the player reports its time.
  useEffect(() => {
    const max = s.videoMaxSeconds;
    if (!item || item.kind !== 'video' || !slideshow || halted || beatDriving || keepOne || !(max > 0 && max < 2)) return;
    let done = false;
    const t = setInterval(() => {
      const v = videoRef.current;
      if (done || !v || v.paused || v.currentTime - videoStart.current < max) return;
      done = true;
      go('next', true);
    }, 25);
    return () => clearInterval(t);
  }, [item?.key, again, slideshow, halted, beatDriving, keepOne, s.videoMaxSeconds, go]); // eslint-disable-line react-hooks/exhaustive-deps

  // ---- time to next slide (begin): what the ring by the Slideshow button shows ----
  const ringOn = prefs.slideRing !== false && slideshow && !mini && !props.compact;
  const beatBase = useRef(0);
  useEffect(() => {
    beatBase.current = beat.live.pulse;
  }, [item?.key, again]); // eslint-disable-line react-hooks/exhaustive-deps
  const ringNow = useRef<() => RingInfo | null>(() => null);
  ringNow.current = () => {
    if (!item || (keepOne && !failed)) return null;
    if (beatDriving && !failed) return { mode: 'beat', every: beat.every, filled: beatFilled(beat.live.pulse, beatBase.current, beat.every), running: !halted };
    const c = slideClock.current;
    if (c.key === `${item.key}:${again}` && c.ms > 0) return { mode: 'time', frac: clockFrac(c, performance.now()), running: c.since != null, segments: c.segments };
    const v = videoRef.current;
    if (isVideo && v && (loop.a == null || loop.b == null)) {
      const f = videoFrac(v.currentTime, videoStart.current, v.duration, s.videoMaxSeconds);
      if (f != null) return { mode: 'time', frac: f, running: !v.paused && !halted, segments: 1 };
    }
    return null;
  };
  const readRing = useCallback(() => ringNow.current(), []);
  // ---- time to next slide (end) ----

  // ---- decoding ahead (picturecache.ts) --------------------------------------------------
  // Once this item shows, the next two in the direction you are going (and one
  // behind) are decoded, videos load their first part; the last few pictures
  // stay decoded, so going back and forth is instant. Not in multi-screen panels.
  const preloads = !props.compact && !mini;
  useEffect(() => viewerOpened(), []);
  const shownNow = !!item && (failed || !isPicture || !!imgInfo);
  useEffect(() => {
    const p = listRef.current;
    if (!preloads || !item || !p || !shownNow) return;
    const t = setTimeout(() => {
      const fwd = travel.current === 'next';
      const near = [...(fwd ? p.peek(2) : p.peekBack(2)), ...(fwd ? p.peekBack(1) : p.peek(1))].filter((x) => x.key !== item.key);
      const dpr = window.devicePixelRatio || 1;
      const box = stageWH.w > 0 && stageWH.h > 0 ? { w: Math.round(stageWH.w * dpr), h: Math.round(stageWH.h * dpr), fit: s.fit } : undefined;
      preloadPictures(near.map((x) => ({ src: x.src, kind: x.kind, size: x.width && x.height ? { w: x.width, h: x.height } : null })), box);
      warmVideos(near.filter((x) => x.kind === 'video').map((x) => x.src));
    }, isPicture ? 30 : 400);
    return () => clearTimeout(t);
  }, [item?.key, shownNow, preloads]); // eslint-disable-line react-hooks/exhaustive-deps

  // How long a transition takes ("Transition speed"), but with beat sync never longer than
  // about a third of the time between changes, so it keeps up with fast music.
  // Nor longer than about a third of how long the item stays.
  const fadeFor = (it: PlayItem | null) => (s.transition === 'none' ? 0
    : transitionMs(s.fadeMs, beatDriving ? beat.bpm : null, beat.every, it && slideshow && !beatDriving && !keepOne ? stayMs(s, it) : null));
  const fadeMs = fadeFor(item);

  // "Line up faces": the main face stays at the same place and size from picture to picture.
  const align = useFaceAlign({
    fadeMs,
    on: !!prefs.alignFaces && slideshow && !mini,
    item,
    natural: isPicture && imgInfo ? { w: imgInfo.width, h: imgInfo.height } : null,
    stage: stageWH,
    fit: s.fit,
    blocked: zoomed || failed || rot !== 0,
    person: props.person,
    upcoming: () => listRef.current?.peek(5) ?? [],
    layer: kbRef,
    kenBurns: !!(props.kenBurns || s.kenBurns),
    showMs: s.imageSeconds * 1000,
    halted,
  });
  alignSnap.current = align.snap;

  // Slow pan and zoom over each picture during the slideshow.
  const kenBurns = (props.kenBurns || s.kenBurns) && slideshow && item?.kind === 'image' && !zoomed && !failed && !align.lining;
  useEffect(() => {
    const el = kbRef.current;
    if (!el || !kenBurns || typeof el.animate !== 'function') return;
    const p = kenBurnsPath();
    const tf = (k: { s: number; x: number; y: number }) => `translate(${k.x}%, ${k.y}%) scale(${k.s})`;
    const a = el.animate([{ transform: tf(p.from) }, { transform: tf(p.to) }], {
      duration: Math.max(1500, s.imageSeconds * 1000 + 800),
      easing: 'ease-in-out',
      fill: 'both',
    });
    kbAnim.current = a;
    return () => {
      a.cancel();
      kbAnim.current = null;
    };
  }, [item?.key, kenBurns]); // eslint-disable-line react-hooks/exhaustive-deps
  // The same picture stays for another turn: it drifts back the way it came.
  useEffect(() => {
    if (again) kbAnim.current?.reverse();
  }, [again]);
  useEffect(() => {
    const a = kbAnim.current;
    if (!a) return;
    if (halted) a.pause();
    else if (a.playState === 'paused') a.play();
  }, [halted, kenBurns]);

  // ---- zoom, rectangle zoom, panning, wheel ---------------------------------------------

  const isDoc = item?.kind === 'text' || item?.kind === 'pdf';
  const stageSize = () => {
    const r = stageRef.current?.getBoundingClientRect();
    return r ? { left: r.left, top: r.top, w: r.width, h: r.height } : { left: 0, top: 0, w: 1, h: 1 };
  };
  /** The zoom at which one picture pixel is one screen pixel (null while the size isn't known). */
  const realNow = useRef<number | null>(null);
  const zoomAt = (px: number, py: number, factor: number) => setZoom((z) => zoomBy(z, factor, px, py, stageSize(), realNow.current));
  /** 1: the picture's own pixels, around the middle. */
  const realSize = () => {
    const real = realNow.current;
    if (real == null) return;
    const st = stageSize();
    setRect(null);
    setZoom((z) => zoomTo(z, real, st.w / 2, st.h / 2, st, real));
    setFlash(real > MAX_ZOOM ? 'Zoomed in as far as it goes' : 'Real size: 100 % of its own pixels · 0 fits it again');
  };
  const lastClick = useRef({ t: 0, x: 0, y: 0 });

  // Wheel needs a non-passive listener so Ctrl+wheel doesn't zoom the whole window.
  useEffect(() => {
    const el = stageRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      if (mini) return; // the page behind scrolls
      if ((e.target as HTMLElement).closest?.('.audio-view')) return; // the music player: its volume, its position (never the next song)
      const doc = isDoc;
      if (e.ctrlKey) {
        e.preventDefault();
        const f = Math.exp(-e.deltaY * 0.0018);
        if (doc) setDocZoom((d) => Math.min(6, Math.max(0.3, d * f)));
        else {
          const st = stageSize();
          zoomAt(e.clientX - st.left, e.clientY - st.top, f);
        }
        return;
      }
      if (doc) return; // scroll inside the text / PDF
      e.preventDefault();
      // Zoomed in: the wheel moves around the picture (Shift = sideways) instead of changing it.
      if (zoomedIn) {
        const k = e.deltaMode === 1 ? 40 : e.deltaMode === 2 ? 800 : 1;
        const dx = (e.shiftKey ? e.deltaY : e.deltaX) * k;
        const dy = (e.shiftKey ? 0 : e.deltaY) * k;
        setZoom((z) => clampZoom({ s: z.s, x: z.x - dx, y: z.y - dy }, stageSize()));
        return;
      }
      // Every notch of a mouse wheel moves one item; touchpads (many small
      // deltas) move one item per ~half a notch of scrolling.
      const now = Date.now();
      const px = e.deltaMode === 1 ? e.deltaY * 40 : e.deltaMode === 2 ? e.deltaY * 800 : e.deltaY;
      if (now - lastWheel.current > 250 || Math.sign(px) !== Math.sign(wheelAcc.current)) wheelAcc.current = 0;
      lastWheel.current = now;
      wheelAcc.current += px;
      if (Math.abs(wheelAcc.current) < 50) return;
      if (now - lastWheelStep.current < 45) return; // one physical notch sometimes arrives as two events
      lastWheelStep.current = now;
      const dir = wheelAcc.current > 0 ? 'next' : 'prev';
      wheelAcc.current = 0;
      go(dir);
    };
    el.addEventListener('wheel', onWheel, { passive: false });
    return () => el.removeEventListener('wheel', onWheel);
  }); // eslint-disable-line react-hooks/exhaustive-deps

  const onStagePointerDown = (e: React.PointerEvent) => {
    // (An item that couldn't be shown can still be swiped away.)
    if (!item || isDoc || mini || (failed && !swipeOn)) return;
    const st = stageSize();
    const x0 = e.clientX - st.left;
    const y0 = e.clientY - st.top;
    const target = e.currentTarget as HTMLElement;
    target.setPointerCapture(e.pointerId);
    if (e.button === 2) {
      // Right button: move the zoomed picture.
      panMoved.current = false;
      if (!zoomedIn) return;
      let lx = e.clientX;
      let ly = e.clientY;
      const move = (ev: PointerEvent) => {
        const dx = ev.clientX - lx;
        const dy = ev.clientY - ly;
        if (Math.abs(dx) + Math.abs(dy) > 0) panMoved.current = true;
        lx = ev.clientX;
        ly = ev.clientY;
        setZoom((z) => clampZoom({ ...z, x: z.x + dx, y: z.y + dy }, stageSize()));
      };
      const up = () => {
        target.removeEventListener('pointermove', move);
        target.removeEventListener('pointerup', up);
      };
      target.addEventListener('pointermove', move);
      target.addEventListener('pointerup', up);
      return;
    }
    if (e.button !== 0) return;
    // ---- swiping (begin): sideways beside the picture, or in the wide strips at the far left / right ----
    const zone = swipeOn ? edgeZoneAt(x0, st.w) : null;
    const pic = drawn ? onPicture(x0, y0, clipBox(drawn, st.w, st.h)) : false;
    // (Shift: always the rectangle.)
    const swipeHere = swipeOn && !rect && !e.shiftKey && (!pic || (zone != null && !depthByMouse));
    const moves = zoomedIn && !e.shiftKey;
    const layer = txRef.current;
    const t0 = performance.now();
    let follow = 0;
    // ---- swiping (end) ----
    let mode: 'click' | 'rect' | 'swipe' | 'move' = 'click';
    let lastX = x0;
    let lastY = y0;
    const move = (ev: PointerEvent) => {
      const x1 = ev.clientX - st.left;
      const y1 = ev.clientY - st.top;
      if (mode === 'click') {
        const dist = Math.hypot(x1 - x0, y1 - y0);
        if (moves) {
          if (dist < 4) return;
          mode = 'move';
          target.style.cursor = 'grabbing';
          setRect(null);
        } else if (swipeHere && isSideways(x1 - x0, y1 - y0)) {
          mode = 'swipe';
          tx.stop();
        } else if (dist >= (swipeHere ? DRAG_START : 6)) mode = 'rect';
        else return;
      }
      if (mode === 'move') {
        const dx = x1 - lastX;
        const dy = y1 - lastY;
        lastX = x1;
        lastY = y1;
        setZoom((z) => clampZoom({ ...z, x: z.x + dx, y: z.y + dy }, st));
        return;
      }
      if (mode === 'swipe') {
        // The item follows the mouse a bit.
        const dx = x1 - x0;
        follow = followPx(dx, canGo(dx < 0 ? 'next' : 'prev'));
        if (layer) layer.style.transform = `translateX(${follow}px)`;
        return;
      }
      if (!failed) setDrawing({ x: Math.min(x0, x1), y: Math.min(y0, y1), w: Math.abs(x1 - x0), h: Math.abs(y1 - y0) });
    };
    const up = (ev: PointerEvent) => {
      target.removeEventListener('pointermove', move);
      target.removeEventListener('pointerup', up);
      target.removeEventListener('pointercancel', up);
      const x1 = ev.clientX - st.left;
      const y1 = ev.clientY - st.top;
      setDrawing(null);
      if (mode === 'move') {
        target.style.cursor = '';
        return;
      }
      if (mode === 'swipe') {
        const end = ev.type === 'pointercancel' ? 'back' : swipeEnd(x1 - x0, y1 - y0, performance.now() - t0, st.w);
        if (layer) layer.style.transform = '';
        if (end !== 'back' && canGo(end)) go(end, false, { effect: 'slide', fromPx: follow });
        else if (layer && follow && typeof layer.animate === 'function') {
          // A short drag: it springs back.
          layer.animate([{ transform: `translateX(${follow}px)` }, { transform: 'translateX(0)' }], { duration: 180, easing: 'ease-out' });
        }
        return;
      }
      if (mode === 'rect') {
        if (failed) return;
        const r = { x: Math.min(x0, x1), y: Math.min(y0, y1), w: Math.abs(x1 - x0), h: Math.abs(y1 - y0) };
        if (r.w > 12 && r.h > 12) setRect(r);
        return;
      }
      // A plain click.
      if (swipeHere && zone) {
        go(zone);
        return;
      }
      if (rect) {
        const inside = x1 >= rect.x && x1 <= rect.x + rect.w && y1 >= rect.y && y1 <= rect.y + rect.h;
        if (inside) setZoom((z) => zoomToRect(z, rect, st));
        setRect(null);
        return;
      }
      if (ev.type === 'pointercancel') return;
      // A double click: 2x at the mouse, and back. (In multi-screen it shows that window alone.)
      const now = performance.now();
      const was = lastClick.current;
      const twice = !props.compact && !props.bare && !failed && now - was.t < 350 && Math.hypot(x1 - was.x, y1 - was.y) < 8;
      lastClick.current = twice ? { t: 0, x: 0, y: 0 } : { t: now, x: x1, y: y1 };
      // (The second click of a double click puts play / pause back as it was.)
      if (item.kind === 'video' || (item.kind === 'gif' && !slideshow)) setPaused((p) => !p);
      if (twice && (isPicture || isVideo)) setZoom((z) => (isZoomed(z) ? NO_ZOOM : zoomTo(z, 2, x1, y1, st)));
    };
    target.addEventListener('pointermove', move);
    target.addEventListener('pointerup', up);
    target.addEventListener('pointercancel', up);
  };
  /** The faint arrow in an edge zone while the mouse is over it. */
  const onStageHover = (e: React.PointerEvent) => {
    if (e.buttons) return;
    let z: Side | null = null;
    if (swipeOn && !rect && !(e.target as HTMLElement).closest('.face-layer button, .face-layer [role=dialog]')) {
      const st = stageSize();
      const x = e.clientX - st.left;
      const y = e.clientY - st.top;
      z = edgeZoneAt(x, st.w);
      if (z && depthByMouse && drawn && onPicture(x, y, clipBox(drawn, st.w, st.h))) z = null;
    }
    if (z !== edgeHover) setEdgeHover(z);
  };

  // Music has its own volume (many keep videos muted): while a song shows, the same buttons and keys work on that.
  const [song, setSong] = useState(() => ({ volume: savedVolume(), muted: false }));
  const sound = isAudio ? song : s;
  // Video element follows play/pause, speed and volume.
  const volume = Math.max(0, Math.min(1, sound.volume * (props.masterVolume ?? 1)));
  // Slideshow videos stay quiet while beat sync listens (so they don't confuse it).
  const beatQuiet = slideshow && s.beatSync && !keepOne && !isAudio;
  const muted = sound.muted || !!props.masterMuted || beatQuiet;
  useEffect(() => {
    const v = videoRef.current;
    if (!v) return;
    v.volume = volume;
    v.muted = muted;
    if (!s.speedRamp) v.playbackRate = s.speed; // Speed ramp sets it itself (speedrampHook.ts)
    const resumed = wasPaused.current && !halted;
    wasPaused.current = halted;
    if (halted) v.pause();
    else if (v.paused && (!v.ended || resumed)) v.play().catch(() => {}); // play() after the end starts over
  });

  // Learn the video's frame length (for single-frame steps).
  useEffect(() => {
    const v = videoRef.current as (HTMLVideoElement & { requestVideoFrameCallback?: (cb: (now: number, m: { mediaTime: number }) => void) => number; cancelVideoFrameCallback?: (h: number) => void }) | null;
    if (!v || !isVideo || !v.requestVideoFrameCallback) return;
    let last: number | null = null;
    let samples = 0;
    let handle = 0;
    const cb = (_now: number, m: { mediaTime: number }) => {
      if (last != null) {
        const d = m.mediaTime - last;
        if (d > 0.004 && d < 0.2) {
          frameDur.current = frameDur.current ? Math.min(frameDur.current, d) : d;
          samples += 1;
        }
      }
      last = m.mediaTime;
      if (samples < 40) handle = v.requestVideoFrameCallback!(cb);
    };
    handle = v.requestVideoFrameCallback(cb);
    return () => v.cancelVideoFrameCallback?.(handle);
  }, [item?.key, isVideo]);

  // A–B loop for videos.
  useEffect(() => {
    const v = videoRef.current;
    if (!v || !isVideo || loop.a == null || loop.b == null) return;
    const lo = Math.min(loop.a, loop.b);
    const hi = Math.max(loop.a, loop.b);
    let raf = 0;
    const check = () => {
      if (v.currentTime >= hi || v.ended) {
        v.currentTime = lo;
        if (!paused) v.play().catch(() => {});
      }
      raf = requestAnimationFrame(check);
    };
    raf = requestAnimationFrame(check);
    return () => cancelAnimationFrame(raf);
  }, [loop, isVideo, paused, item?.key]);

  // A–B loop for GIFs (frames).
  useEffect(() => {
    if (!isGif) return;
    imgRef.current?.setLoop(loop.a != null && loop.b != null ? { a: loop.a, b: loop.b } : null);
  }, [loop, isGif]);

  // Tell auto-lock that something is playing.
  const plays = (isVideo || isAudio) && !failed;
  const isPlaying = !!item && !halted && (slideshow || plays);
  useEffect(() => {
    reportPlaying(props.activityId, isPlaying, !isAudio);
    return () => reportPlaying(props.activityId, false);
  }, [isPlaying, isAudio, props.activityId]);
  // Big 3D models leave the graphics card a few seconds after the last viewer closed.
  useEffect(() => viewerIsOpen(), []);
  // A video playing: background work goes slower meanwhile (bgpace.ts).
  const videoOn = isVideo && plays && !halted;
  useEffect(() => {
    if (!videoOn) return;
    setVideoPlaying(true);
    return () => setVideoPlaying(false);
  }, [videoOn]);

  // ---- continue watching: long videos opened by hand remember where you were ----
  const lastPos = useRef<{ id: number; at: number; dur: number; saved: number | null | undefined } | null>(null);
  const saveResume = useCallback((leaving = true) => {
    const p = lastPos.current;
    if (!p) return;
    const ms = resumeValue(p.at, p.dur);
    if (ms === p.saved) return;
    // While it plays: only every 15 s of the video (each one is a change to the library).
    if (!leaving && ms != null && p.saved != null && Math.abs(ms - p.saved) < 15_000) return;
    p.saved = ms;
    api.setResume(p.id, ms).catch(() => {});
    noteResume(p.id, ms);
    // This list's copy follows, so coming back to it starts at the right place.
    const it = props.items.find((x) => x.itemId === p.id);
    if (it) it.resumeMs = ms;
  }, [props.items]);
  useEffect(() => {
    if (!isVideo || halted || slideshow) return;
    const t = setInterval(() => saveResume(false), 5000);
    return () => clearInterval(t);
  }, [isVideo, halted, slideshow, saveResume, item?.key]);
  // On leaving the video (another item, or closing the viewer).
  useEffect(() => () => {
    saveResume();
    lastPos.current = null;
  }, [item?.key]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => {
    if (resumed == null) return;
    const t = setTimeout(() => setResumed(null), 6000);
    return () => clearTimeout(t);
  }, [resumed]);

  /** "Videos start at a random point": never so late that their time would be cut short. */
  const randomStart = (d: number) => Math.random() * Math.max(0, d - Math.min(s.videoMaxSeconds > 0 ? s.videoMaxSeconds : 30, d / 2));
  const onVideoMeta = () => {
    const v = videoRef.current;
    if (!v) return;
    const d = Number.isFinite(v.duration) ? v.duration : 0;
    setVidSize(v.videoWidth && v.videoHeight ? { w: v.videoWidth, h: v.videoHeight } : null);
    let start = 0;
    // Opened by hand (not in a slideshow): carry on where you left off.
    const back = !slideshow && item?.itemId != null ? resumeStart(item.resumeMs, d) : 0;
    if (back > 0) {
      start = back;
      setResumed(back);
    } else if (s.videoRandomStart && d > 10) {
      start = randomStart(d);
    }
    v.currentTime = start;
    videoStart.current = start;
    setTime({ at: start, dur: d });
  };

  const onVideoTime = () => {
    const v = videoRef.current;
    if (!v) return;
    const dur = Number.isFinite(v.duration) ? v.duration : 0;
    setTime({ at: v.currentTime, dur });
    if (!slideshow && item?.itemId != null) {
      const p = lastPos.current;
      if (p && p.id === item.itemId) {
        p.at = v.currentTime;
        p.dur = dur;
      } else lastPos.current = { id: item.itemId, at: v.currentTime, dur, saved: item.resumeMs };
    }
    // With the beat in charge, videos move on with the music instead.
    if (slideshow && !beatDriving && !keepOne && s.videoMaxSeconds > 0 && v.currentTime - videoStart.current >= s.videoMaxSeconds) go('next', true);
  };

  const onVideoEnd = () => {
    if (lastPos.current) {
      // Watched to the end: nothing to continue.
      lastPos.current.at = lastPos.current.dur;
      saveResume();
    }
    if (loop.a != null && loop.b != null) return; // the loop takes over
    if (keepOne) {
      // (Normally the video loops by itself and never ends.)
      const v = videoRef.current;
      if (v) {
        v.currentTime = 0;
        v.play().catch(() => {});
      }
    } else if (slideshow) go('next', true);
    else setPaused(true); // it stands still at the end: nothing plays any more, and one press plays it again
  };

  /** The same video or song plays again (a list of one). */
  const onAgain = () => {
    if (!slideshow) setPaused(false); // (it stood at its end)
    const v = videoRef.current;
    if (!v) return setAudioAgain((n) => n + 1);
    const d = Number.isFinite(v.duration) ? v.duration : 0;
    const start = s.videoRandomStart && d > 10 ? randomStart(d) : 0;
    v.currentTime = start;
    videoStart.current = start;
    v.play().catch(() => {});
  };

  // The video element is memoised; its handlers always reach this render's state.
  const onVideoShown = () => item && setShownKey(item.key);
  // Timing panel (perf.ts): opening the viewer, and each next item, until it shows.
  const shownStep = () => {
    endStep('Open picture');
    endStep('Next item');
  };
  useEffect(() => {
    if (!cur?.key) return;
    // Text, PDFs, music and other files draw themselves: not timed.
    if (cur.kind === 'text' || cur.kind === 'pdf' || storedOnly(cur.kind)) return shownStep();
    if (!stepRunning('Open picture')) beginStep('Next item', cur.kind);
  }, [cur?.key]); // eslint-disable-line react-hooks/exhaustive-deps
  const vh = useRef({ meta: onVideoMeta, time: onVideoTime, end: onVideoEnd, shown: onVideoShown, again: onAgain });
  vh.current = { meta: onVideoMeta, time: onVideoTime, end: onVideoEnd, shown: () => { shownStep(); onVideoShown(); }, again: onAgain };

  // ---- where the picture is drawn (face boxes, the grow / shrink animation) ------------------

  useEffect(() => {
    const el = stageRef.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setStageWH({ w: el.clientWidth, h: el.clientHeight }));
    ro.observe(el);
    setStageWH({ w: el.clientWidth, h: el.clientHeight });
    return () => ro.disconnect();
  }, []);
  const natural = isPicture && imgInfo ? { w: imgInfo.width, h: imgInfo.height } : isVideo ? vidSize : null;
  // Turned, the fit uses the turned shape.
  const drawn: Box | null = natural && stageWH.w > 0 && !failed ? turnedRect(stageWH.w, stageWH.h, natural.w, natural.h, s.fit, rot, zoom) : null;
  realNow.current = natural && stageWH.w > 0 && !failed
    ? realScale(turnedSize(natural, rot).w, turnedRect(stageWH.w, stageWH.h, natural.w, natural.h, s.fit, rot).width, window.devicePixelRatio || 1) : null;
  // Fit / Original size in a shaped panel: the media goes in the biggest rectangle inside the shape.
  const sizeHint = natural ?? (item?.width && item.height && (isPicture || isVideo) ? { w: item.width, h: item.height } : null);
  const fitAspect = sizeHint ? (() => { const t = turnedSize(sizeHint, rot); return t.w / t.h; })() : 0;
  const fitAreaFn = props.fitArea;
  const area = useMemo(() => (s.fit !== 'cover' && fitAreaFn && fitAspect > 0 && !failed && (isPicture || isVideo) ? fitAreaFn(fitAspect) : null),
    [s.fit, fitAreaFn, fitAspect, failed, isPicture, isVideo]);
  const blurOn = !!s.blurBg && s.fit !== 'cover' && !failed && !mini && !!item && (isPicture || isVideo);

  // ---- transitions between items (transitions.ts, ItemTransition.tsx) ---------------------------
  const txRef = useRef<HTMLDivElement>(null);
  /** A stage-sized copy of what is on screen now (the picture's canvas, or the video's frame). */
  const snapshot = (): HTMLCanvasElement | null => {
    const st = stageRef.current;
    if (!st || !st.clientWidth || !st.clientHeight || isDoc) return null;
    const dpr = window.devicePixelRatio || 1;
    const c = document.createElement('canvas');
    c.width = Math.round(st.clientWidth * dpr);
    c.height = Math.round(st.clientHeight * dpr);
    const ctx = c.getContext('2d');
    if (!ctx) return null;
    const sr = st.getBoundingClientRect();
    let any = false;
    for (const cv of kbRef.current?.querySelectorAll<HTMLCanvasElement>('canvas.media-canvas, canvas.look-canvas') ?? []) {
      if (!cv.width || !cv.height || cv.style.visibility === 'hidden' || cv.closest('.upscaled-layer.hide')) continue;
      const r = cv.getBoundingClientRect();
      ctx.drawImage(cv, (r.left - sr.left) * dpr, (r.top - sr.top) * dpr, r.width * dpr, r.height * dpr);
      any = true;
    }
    const v = videoRef.current;
    if (!any && v && v.readyState >= 2 && drawn && rot === 0) {
      ctx.drawImage(v, drawn.left * dpr, drawn.top * dpr, drawn.width * dpr, drawn.height * dpr);
      any = true;
    }
    return any ? c : null;
  };
  /** What is current has been drawn (or can't be). */
  const itemShown = !item || failed || isDoc || storedOnly(item.kind) || shownKey === item.key;
  useEffect(() => {
    const a = autoMove.current;
    if (itemShown && a && a.to === item?.key) a.shownAt ??= performance.now();
  }, [itemShown, item?.key]);
  const tx = useItemTransition({ layer: txRef, snapshot, itemKey: item?.key, ready: itemShown });
  const lastEffect = useRef<Effect | null>(null);
  txStart.current = (dir, how) => {
    if (mini) return;
    // "Line up faces" crossfades by itself.
    if (!how && prefs.alignFaces && slideshow) return;
    const effect = how?.effect ?? pickEffect(s.transition, lastEffect.current);
    if (!effect) return;
    // A swipe always slides on, quickly (even with the transition set to None).
    const own = fadeFor(listRef.current?.current() ?? null); // (the one coming in)
    const ms = how ? Math.min(420, Math.max(220, own)) : own;
    // Endless zoom dives into the biggest face shown, if any.
    const face = effect === 'endless' && drawn && stageWH.w > 0 ? [...shownFaces].sort((a, b) => b.w * b.h - a.w * a.h)[0] : undefined;
    const spot = face && drawn ? { x: (drawn.left + (face.x + face.w / 2) * drawn.width) / stageWH.w, y: (drawn.top + (face.y + face.h / 2) * drawn.height) / stageWH.h } : null;
    if (tx.start(effect, dir === 'next' ? 1 : -1, ms, how?.fromPx ?? 0, spot) && !how) lastEffect.current = effect;
  };
  // ---- swiping between items (swipe.ts) ----
  const swipeOn = prefs.swipeNav !== false && !mini && !props.compact && !props.bare && !zoomedIn && !isDoc && !!item && !editing;
  const canGo = (dir: Side) => {
    const i = listRef.current?.index() ?? -1;
    const n = props.items.length - goneCount;
    return n > 1 && (s.repeat !== 'off' || i < 0 || (dir === 'next' ? i < n - 1 : i > 0));
  };

  // ---- faces ------------------------------------------------------------------------------------

  const faceCapable = inVault && !props.compact && !mini && (isPicture || isVideo) && !failed;
  const showFaces = faceCapable && (prefs.faceBoxes || faceFlash);
  useEffect(() => {
    if (!showFaces || item?.itemId == null) return;
    let alive = true;
    api.facesOf(item.itemId, hiddenFaces).then((f) => alive && setFaces(f)).catch(() => {});
    return () => {
      alive = false;
    };
  }, [showFaces, item?.key, faceReload, hiddenFaces]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => {
    if (!faceFlash || faceAsking) return;
    const t = setTimeout(() => setFaceFlash(false), 3000);
    return () => clearTimeout(t);
  }, [faceFlash, faceReload, faceAsking]);
  const what = isVideo ? 'video' : 'picture';
  // Ctrl+Z put faces back.
  useEffect(() => onFacesPutBack(() => setFaceReload((n) => n + 1)), []);
  const flashFaces = async () => {
    if (item?.itemId == null) return;
    const id = item.itemId;
    const list = await api.facesOf(id, hiddenFaces).catch(() => [] as FaceBox[]);
    if (listRef.current?.current()?.itemId !== id) return;
    setFaces(list);
    if (visibleFaces(list, poorFaces).length) {
      setFaceFlash(true);
      setFaceReload((n) => n + 1);
    } else setFlash(`No faces found in this ${what}`);
  };
  /** Looks for faces again; `reset` first forgets every face (names, "not
   *  important") in this item so they can all be marked again. */
  const scanFaces = async (reset = false, id = item?.itemId, thing = what) => {
    if (id == null) return;
    const here = () => listRef.current?.current()?.itemId === id;
    const token = ++scanToken.current;
    try {
      if (reset) {
        await undoable(`Reset the faces in this ${what}`, () => api.facesReset([id]), (before) => {
          scanToken.current += 1; // what is found meanwhile isn't told any more
          return api.facesResetUndo(before);
        });
        if (here()) setFaces([]);
      }
      // (A pause that was on is over: you asked for this one.)
      await askFaceScan({ ids: [id], again: true }, '', true);
    } catch (e) {
      setFlash(`Couldn't look for faces: ${errText(e)}`);
      return;
    }
    setFlash(reset ? `Faces forgotten · looking again in this ${thing}…` : `Looking for faces in this ${thing}…`);
    if (!here()) return;
    for (let i = 0; i < 60; i++) {
      await new Promise((r) => setTimeout(r, 1500));
      if (token !== scanToken.current) return; // moved on to another item
      // Nothing is said about faces until this one has really been scanned.
      const waiting = await api.facesWaiting([id]).catch(() => [id]);
      if (token !== scanToken.current) return;
      if (waiting.length) {
        if (i % 8 === 7) setFlash(`Still waiting to look for faces in this ${what}…`);
        continue;
      }
      const list = await api.facesOf(id, hiddenFaces).catch(() => [] as FaceBox[]);
      const unread = await api.facesSplit([id]).then((s) => !!s.failed?.length).catch(() => false);
      if (token !== scanToken.current) return;
      setFaces(list);
      const n = visibleFaces(list, poorFaces).length;
      if (n) {
        setFaceFlash(true);
        setFaceReload((k) => k + 1);
      }
      setFlash(n ? (n === 1 ? 'Found 1 face' : `Found ${n} faces`) : unread ? `This ${what} couldn't be read to look for faces` : `No faces found in this ${what}`);
      return;
    }
    if (token === scanToken.current) setFlash(`The face scan hasn't come to this ${what} yet. Its faces show once it has.`);
  };
  const shownFaces = showFaces ? visibleFaces(facesAt(faces, isVideo, time.at), poorFaces).map((f) => turnBox(f, rot)) : [];
  const toggleHiddenFaces = () => {
    const on = !hiddenFaces;
    setHiddenFaces(on);
    setFlash(on ? "Showing 'not important' faces too" : "'Not important' faces hidden");
    if (on && !prefs.faceBoxes) {
      setFaceFlash(true);
      setFaceReload((n) => n + 1);
    }
  };
  const togglePoorFaces = () => {
    const on = !poorFaces;
    saveViewerPrefs({ poorFaces: on });
    setFlash(on ? 'Showing poor faces too (small, blurry or turned)' : 'Poor faces hidden');
    if (on && !prefs.faceBoxes) {
      setFaceFlash(true);
      setFaceReload((n) => n + 1);
    }
  };
  const askReset = () => item?.itemId != null && setResetAsk({ id: item.itemId, what });
  const faceTools = {
    showHidden: hiddenFaces, setShowHidden: () => toggleHiddenFaces(), reset: () => askReset(),
    showPoor: poorFaces, setShowPoor: () => togglePoorFaces(),
  };

  // The offline AI upscaler (still pictures in the vault, full viewer only).
  const up = useUpscale({ item, enabled: inVault && item?.kind === 'image' && !props.compact && !props.bare && !mini && !failed,
    keys: !!props.keys, onMessage: flashMade, onSaved: () => { lastTurn.current = peekUndo(); }, onStart: () => setPaused(true) });
  const upLayer = useRef<HTMLDivElement>(null);

  // ---- 3D photos (begin): gentle depth parallax for still pictures ----------------------------
  // On (3D ▾ → Gentle 3D motion) it moves pictures in slideshows, fitted to each picture's time, and
  // over and over while a picture is simply open. It works inside the same layer as slow pan and
  // zoom and Line up faces, so those still apply; pictures without a depth map (or without the
  // pack) simply show as usual.
  const depthAuto = !!prefs.depthAuto;
  const [depthPackOk, setDepthPackOk] = useState(false);
  // (Asked again when another depth model or detail is chosen: maps from the old one are forgotten.)
  const depthMoving = !!prefs.depthMoving;
  useEffect(() => {
    if (!depthAuto && !prefs.depthMouse && !depthMoving) return;
    let alive = true;
    depthPack().then((i) => {
      if (!alive) return;
      setDepthPackOk(!!i?.available);
      setDepthModelKey(i?.available ? `${i.model ?? ''}@${i.inputSide ?? ''}~${depthSetup()?.soft ?? 1}` : '');
    });
    return () => {
      alive = false;
    };
  }, [depthAuto, depthMoving, prefs.depthMouse, prefs.depthModel, prefs.depthDetail, prefs.depthEdges, prefs.depthCrisp]);
  /** The model and size in use: the picture starts again with the new model's depth when it changes. */
  const [depthModelKey, setDepthModelKey] = useState('');
  // Just viewing (no slideshow), the movement goes on for as long as the picture is open; only
  // the title card holds it, not a paused slideshow left behind.
  // The 3D button: the picture follows the mouse (slideshow or not); it takes over from the automatic movement.
  const depthByMouse = !!prefs.depthMouse && depthPackOk && !mini && !props.compact;
  const depthRunning = (depthAuto || depthByMouse) && depthPackOk && !mini;
  // Subject effects (still pictures only): Lift-off and friends, from the subject pack.
  const depthLift = !!prefs.depthLift;
  // Picture layers (still pictures, with the outline): sharper depth edges, a light that stays put,
  // 3D only on the subject and layered 3D.
  const depthCrisp = !!prefs.depthCrisp;
  const depthEdges3d = !!prefs.depthEdges3d && !depthCrisp;
  const depthSubjectOnly = !!prefs.depthSubjectOnly;
  const depthLayered = !!prefs.depthLayered;
  // 3D looks (still pictures only; docs/picture-3d-looks-plan.md).
  const depthFocus = !!prefs.depthFocus;
  const depthBorder = !!prefs.depthBorder;
  const depthWiggle = !!prefs.depthWiggle;
  /** A look that uses the outline when it's there (Focus on the subject). */
  const looksOutline = depthFocus && (prefs.depthFocusOn ?? 'subject') === 'subject';
  /** Something that uses the subject outline is on. */
  const outlineWanted = depthLift || depthEdges3d || depthSubjectOnly || depthLayered || looksOutline;
  const [subjectPackOk, setSubjectPackOk] = useState(false);
  /** The subject model and size in use: the outline is worked out again when it changes. */
  const [subjectModelKey, setSubjectModelKey] = useState('');
  useEffect(() => {
    if (!outlineWanted) return;
    let alive = true;
    subjectPack().then((i) => {
      if (!alive) return;
      setSubjectPackOk(!!i?.available);
      setSubjectModelKey(i?.available ? `${i.model ?? ''}@${i.inputSide ?? ''}` : '');
    });
    return () => {
      alive = false;
    };
  }, [outlineWanted, prefs.subjectModel]);
  /** A subject effect shows on this item: a still picture (never a GIF or a video). Lift-off and the light show on their own. */
  const subjectOn = item?.kind === 'image' && depthLift && subjectPackOk && !mini && !props.compact;
  /** The picture layers apply to this item (still pictures with the subject pack). */
  const layersHere = item?.kind === 'image' && subjectPackOk && !mini && !props.compact;
  // Moving pictures (GIFs, animated WebP/PNG) have their own switch; a one-frame GIF counts as a picture.
  const animated = item?.kind === 'gif' && (imgInfo?.frames ?? 0) > 1;
  const isVideo3d = item?.kind === 'video';
  // Videos and GIFs: their prepared 3D (video3d.ts): one per video, made with the choices ticked for it.
  const movingVault = (animated || isVideo3d) && item?.itemId != null;
  const [track, setTrack] = useState<{ key: string; index: TrackIndex | null } | null>(null);
  const [trackTick, setTrackTick] = useState(0);
  useEffect(() => onTrackChange(() => setTrackTick((n) => n + 1)), []);
  useEffect(() => {
    if (!movingVault || !item) return;
    let alive = true;
    const key = item.key;
    void findTrack(item.itemId!, '').then((index) => {
      if (!alive) return;
      setTrack((t) => {
        // More of the same one prepared (a new piece saved while it's open): the pieces are added to the
        // index already playing, so the 3D carries on instead of starting over.
        if (t?.key === key && t.index && index && t.index.tag === index.tag) {
          Object.assign(t.index, index);
          return t;
        }
        return { key, index };
      });
    });
    return () => {
      alive = false;
    };
  }, [movingVault, item?.key, trackTick]); // eslint-disable-line react-hooks/exhaustive-deps
  const trackHere = movingVault && track?.key === item?.key ? track.index : null;
  // Effects on a video or GIF: only what was ticked in its Prepare 3D window (never the pictures' switches).
  const look = trackHere && !mini && !props.compact ? trackLook(trackHere) : null;
  const prep = usePrep3d();
  const prepHere = item?.itemId != null ? prep3dOf(prep, item.itemId) : null;
  /** A still picture (a one-frame GIF counts): the 3D looks apply to it. */
  const stillHere = (item?.kind === 'image' || (item?.kind === 'gif' && !animated)) && !mini && !props.compact;
  /** Wiggle moves the camera on its own (pictures, with the depth pack). */
  const wiggleHere = stillHere && depthWiggle && depthPackOk;
  /** Focus shows on a still camera too. */
  const looksShow = stillHere && depthPackOk && depthFocus;
  /** GIFs and videos move with their own switch (once prepared); pictures with theirs (or with a subject effect or a look on). */
  const depthFor = animated || isVideo3d ? depthMoving && (depthAuto || depthByMouse) && !!trackHere : item?.kind === 'image' || item?.kind === 'gif' ? depthAuto || depthByMouse || subjectOn || wiggleHere || looksShow : false;
  /** Moving on its own, with the mouse or wiggling (a subject effect or a look alone keeps the camera still). */
  const depthMotion = depthAuto || depthByMouse || wiggleHere;
  // Focus on the nearest face: the biggest face found in this picture (pictures in the vault with face data).
  const [faceSpot, setFaceSpot] = useState<{ key: string; at: { x: number; y: number } | null } | null>(null);
  const wantFace = stillHere && depthFocus && prefs.depthFocusOn === 'face' && item?.itemId != null;
  useEffect(() => {
    if (!wantFace || !item) return;
    let alive = true;
    const key = item.key;
    api.facesOf(item.itemId!, false).then((list) => {
      if (!alive) return;
      const big = list.filter((f) => !f.hidden).sort((a, b) => b.w * b.h - a.w * a.h)[0];
      setFaceSpot({ key, at: big ? { x: big.x + big.w / 2, y: big.y + big.h / 2 } : null });
    }).catch(() => alive && setFaceSpot({ key, at: null }));
    return () => {
      alive = false;
    };
  }, [wantFace, item?.key]); // eslint-disable-line react-hooks/exhaustive-deps
  const faceAt = faceSpot && faceSpot.key === item?.key ? faceSpot.at : null;
  const fill = inpaintChoice(prefs);
  /** The looks for the 3D picture (null each when off; none at all for GIFs and videos). */
  const looksHere = useMemo<PictureLooks | undefined>(() => {
    if (!stillHere) return undefined;
    const p = prefs;
    return {
      focus: depthFocus ? {
        on: p.depthFocusOn === 'mouse' || p.depthFocusOn === 'face' ? p.depthFocusOn : 'subject',
        face: faceAt,
        pull: p.depthFocusPull === 'start' || p.depthFocusPull === 'swing' ? p.depthFocusPull : 'off',
        pullSec: p.depthFocusPullSec ?? 1.5,
        blur: p.depthFocusBlur ?? 0.4,
        range: p.depthFocusRange ?? 0.3,
        round: !!p.depthFocusRound,
        mini: !!p.depthFocusMini,
      } : null,
      border: depthBorder ? { size: p.depthBorderSize ?? 0.08, use: p.depthBorderUse === 'moves' ? 'moves' : 'zoom', model: fill } : null,
      wiggle: wiggleHere ? wiggleOptions(p) : null,
      crisp: depthCrisp ? { model: fill } : null,
      sharpFill: !!p.depthFillSharp,
      auto: !!p.depthAutoAmount,
      smart: !!p.depthSmart,
      outline: subjectPackOk && looksOutline,
    };
  }, [stillHere, depthFocus, depthBorder, wiggleHere, depthCrisp, prefs.depthFillSharp, prefs.depthAutoAmount, prefs.depthSmart, faceAt, fill, subjectPackOk, looksOutline,
    prefs.depthFocusOn, prefs.depthFocusPull, prefs.depthFocusPullSec, prefs.depthFocusBlur, prefs.depthFocusRange, prefs.depthFocusRound, prefs.depthFocusMini,
    prefs.depthBorderSize, prefs.depthBorderUse,
    prefs.depthWiggleViews, prefs.depthWiggleSpeed, prefs.depthWiggleOrder, prefs.depthWiggleDir, prefs.depthWiggleSmooth]); // eslint-disable-line react-hooks/exhaustive-deps
  const depthNatural = isVideo3d ? vidSize : imgInfo ? { w: imgInfo.width, h: imgInfo.height } : null;
  // (Pictures with a subject effect on show without the depth pack too: a flat depth map is used.)
  const depth3d = depthFor && (depthPackOk || subjectOn || !!trackHere) && !mini && !zoomed && !failed && rot === 0 && !up.src && !!depthNatural && !props.compact;
  // Real 3D (SHARP): worked out for the picture you stay on; the usual 3D shows until it is there.
  const sharpHere = !!prefs.depthSharp && depth3d && depthMotion && !wiggleHere && item?.kind === 'image';
  const [splat, setSplat] = useState<{ key: string; scene: Uint8Array } | null>(null);
  const [splatLive, setSplatLive] = useState('');
  useEffect(() => {
    setSplat(null);
    setSplatLive('');
    if (!sharpHere || !item) return;
    let alive = true;
    const { key, src } = item;
    const wait = setTimeout(async () => {
      const i = await sharpPack();
      if (!alive) return;
      if (!i?.available) {
        if (!toldNoSharp) setFlash(`${W.sharp.name}: ${i?.problem ?? 'not there'}`);
        toldNoSharp = true;
        return;
      }
      try {
        const scene = await sceneFor(src, () => alive, () => alive && setFlash(`${W.sharp.name}: working this picture out (10 to 20 seconds, once)`), !slideshow);
        if (alive && scene) setSplat({ key, scene });
      } catch (e) {
        if (alive) setFlash(errText(e));
      }
    }, 700);
    return () => {
      alive = false;
      clearTimeout(wait);
    };
  }, [sharpHere, item?.key, slideshow]); // eslint-disable-line react-hooks/exhaustive-deps
  const splatHere = sharpHere && splat && splat.key === item?.key ? splat.scene : null;
  // A video or GIF with 3D on that isn't prepared yet: said once.
  const unprepared = movingVault && depthMoving && (depthAuto || depthByMouse) && track?.key === item?.key && !track?.index && !mini && !props.compact;
  const toldUnprepared = useRef('');
  useEffect(() => {
    if (!unprepared || !item || toldUnprepared.current === item.key) return;
    toldUnprepared.current = item.key;
    setFlash(prepHere != null ? '3D: being prepared (it shows once ready)' : `3D: this ${isVideo3d ? 'video' : 'GIF'} isn't prepared yet · 3D ▾ → Prepare 3D`);
  }, [unprepared, item?.key]); // eslint-disable-line react-hooks/exhaustive-deps
  // Looks (MediaLooks.tsx): Mirror world on anything shown; Echo trail only on media that moves.
  const lookOk = !mini && !zoomed && !failed && !depth3d && !up.src && !!item && (isPicture || isVideo);
  const lookMirror = lookOk ? mirrorLook(s.mirror) : 'off';
  const lookEcho = lookOk && (isVideo || animated) ? echoLook(s.echo) : 'off';
  const lookBox = (lookMirror !== 'off' || lookEcho !== 'off') && drawn ? lookArea(drawn, stageWH.w, stageWH.h) : null;
  /** Each shown GIF frame, for the 3D layer. */
  const gifFeed = useMemo(() => frameFeed(), []);
  // 3D to the beat: listens to the music while it's on and something is in 3D.
  const beat3d = useBeatSync({ enabled: !!prefs.depthBeat && depth3d, everyBeats: 1, minSeconds: 0, onAdvance: () => {} });
  // How many pictures to prepare ahead: more when a slideshow's stays are short (layers.ts aheadCount).
  const stay = slideshow ? (beatDriving && beat.bpm ? (60 / beat.bpm) * beat.every : s.imageSeconds) : null;
  const ahead = aheadCount(stay);
  const hereFirst = item?.kind === 'image' ? [item.src] : [];
  useEffect(() => {
    // The neighbours' depth is worked out ahead (the next pictures and the previous one),
    // so slideshows don't wait and browsing by hand feels instant. Each new item replaces the
    // list, so flicking quickly never piles up work.
    // (The picture here first: while it still loads, nothing has asked for its own yet.)
    if (depthRunning && depthPackOk) depthAhead([...hereFirst, ...pickAhead(listRef.current?.peek(ahead * 2) ?? [], listRef.current?.peekBack(2) ?? [], ahead)], ahead + 1 + hereFirst.length);
  }, [item?.key, depthRunning, depthPackOk, depthModelKey, ahead]);
  useEffect(() => {
    // The same for the subject outlines while something using them is on (pictures only).
    if (outlineWanted && subjectPackOk && !mini) subjectAhead([...hereFirst, ...pickAhead(listRef.current?.peek(ahead * 2) ?? [], listRef.current?.peekBack(2) ?? [], ahead)], ahead + 1 + hereFirst.length);
  }, [item?.key, outlineWanted, subjectPackOk, subjectModelKey, mini, ahead]);
  useEffect(() => {
    // And the slow part for the next two pictures: their layers and border, once the picture here has its own.
    const still = depthRunning || depthWiggle || depthFocus;
    if (mini || props.compact || !(depthLift || ((depthLayered || depthSubjectOnly) && still) || ((depthBorder || depthCrisp) && still && depthPackOk))) return;
    layersAhead(item?.kind === 'image' ? item.src : null, pickAhead(listRef.current?.peek(ahead * 2) ?? [], [], 2));
  }, [item?.key, depthRunning, depthPackOk, subjectPackOk, depthLift, depthLayered, depthSubjectOnly, depthBorder, depthCrisp, depthWiggle, depthFocus, mini]); // eslint-disable-line react-hooks/exhaustive-deps
  // Saved depth maps and outlines: the still pictures here are vault items whose maps can be saved (derived.ts).
  useEffect(() => notePictures(props.items), [props.items]);
  // Prepare while idle: with a 3D or subject effect on, the pictures here are worked out (and saved) after a while
  // without input, one at a time (main viewer only).
  const idleDepth = (depthAuto || !!prefs.depthMouse || depthSubjectOnly || depthLayered || depthEdges3d || depthCrisp) && depthPackOk;
  const idleSubject = outlineWanted && subjectPackOk;
  const idleOn = !!props.keys && !mini && prefs.depthIdlePrepare !== false && (idleDepth || idleSubject);
  useEffect(() => {
    if (!idleOn) return;
    const list = () => {
      // From the picture on screen onwards (in random orders, the list as it is).
      const next = listRef.current?.upcoming() ?? [];
      const all = next.length ? next : props.items;
      return all.filter((x) => x.kind === 'image').map((x) => x.src);
    };
    return startIdlePrepare(list, { depth: idleDepth, subject: idleSubject }, anythingPlaying);
  }, [idleOn, idleDepth, idleSubject, props.items]); // eslint-disable-line react-hooks/exhaustive-deps
  /** Turns Lift-off on or off (checks for the subject pack first). */
  const toggleSubject = async (patch: Partial<ViewerSettings>, on: boolean, text: string) => {
    if (on) {
      const info = await subjectPack(true);
      if (!info?.available) {
        setFlash(packText(info?.problem, NO_SUBJECT_PACK));
        return;
      }
      setSubjectPackOk(true);
      setSubjectModelKey(`${info.model ?? ''}@${info.inputSide ?? ''}`);
    }
    saveViewerPrefs(patch);
    setFlash(text);
  };
  /**
   * Turns one of the picture layers on or off: they need the subject outline (and the depth pack for the
   * ones that only change the 3D); Layered 3D also says when the chosen background fill isn't installed.
   */
  const toggleLayer = async (patch: Partial<ViewerSettings>, on: boolean, text: string, needs: { depth?: boolean; fill?: boolean } = {}) => {
    if (on) {
      const info = await subjectPack(true);
      if (!info?.available) {
        setFlash(packText(info?.problem, NEED_OUTLINE));
        return;
      }
      setSubjectPackOk(true);
      setSubjectModelKey(`${info.model ?? ''}@${info.inputSide ?? ''}`);
      if (needs.depth) {
        const d = await depthPack(true);
        if (d?.available) setDepthPackOk(true);
        else text = `${text} · ${packText(d?.problem, NO_DEPTH_PACK)}`;
      }
      const fill = inpaintChoice(prefs);
      if (needs.fill && fill) {
        const fi = await inpaintPack(fill, true);
        if (!fi?.available) text = packText(fi?.problem, noFillText(fill));
      }
    }
    saveViewerPrefs(patch);
    setFlash(text);
  };
  /** Something made from this item was saved next to it: the folder shows it later, and Ctrl+Z right here takes it away again. */
  const saved = (r: SavedCopy, name: string, where: string) => {
    savedNextTo(r.reused ? [] : [r.id], `“${name}”`);
    if (!r.reused) lastTurn.current = peekUndo();
    flashMade(r.reused ? 'The very same one is already in this folder' : `Saved “${name}” ${where} · Ctrl+Z undoes it`, [r.id]);
  };
  /** Saves the subject cut out at full size (a PNG with a transparent background) next to the original; Ctrl+Z undoes it. */
  const [savingSubject, setSavingSubject] = useState(false);
  const saveSubject = async () => {
    if (!item || item.kind !== 'image' || item.itemId == null || savingSubject) return;
    const it = item;
    const info = await subjectPack(true);
    if (!info?.available) return setFlash(packText(info?.problem, NEED_OUTLINE));
    setSubjectPackOk(true);
    setSavingSubject(true);
    setFlash('Cutting out the subject…');
    try {
      const mask = await subjectOf(it.src, true);
      if (!mask) throw new Error('No clear subject found in this picture.');
      const blob = await subjectPng(it.src, mask);
      const name = derivedName(it.name, null, 'png', 'subject');
      saved(await api.addCopyBytes(it.itemId!, name, new Uint8Array(await bytesOfBlob(blob))), name, 'next to the original');
    } catch (e) {
      setFlash(`Couldn't save the subject: ${errText(e)}`);
    } finally {
      setSavingSubject(false);
    }
  };
  /** Save wiggle as GIF: the wiggle's views as drawn now (every look that's on), one looping GIF next to the original; Ctrl+Z undoes it. */
  const [savingWiggle, setSavingWiggle] = useState(false);
  const wiggleWidth = () => {
    const w = prefs.depthWiggleGifWidth;
    return w === 480 || w === 800 ? w : 640;
  };
  const wiggleMb = () => {
    const w = wiggleWidth();
    const asp = imgInfo && imgInfo.height ? imgInfo.width / imgInfo.height : 1.5;
    const o = wiggleOptions(prefs);
    return (wiggleGifSize(w, Math.round(w / asp), o.views) / 1e6).toFixed(1);
  };
  const saveWiggle = async () => {
    if (!item || item.itemId == null || savingWiggle) return;
    const it = item;
    setSavingWiggle(true);
    setFlash('Making the wiggle GIF…');
    try {
      const { captureWiggle } = await import('./Depth3D');
      const cap = await captureWiggle(it.src, wiggleWidth());
      if (!cap) throw new Error('The 3D picture isn\'t showing (turn the 3D on for this picture).');
      if (cap.pending) {
        setFlash('Still working out this picture\'s 3D (layers, border or depth) · try again in a moment');
        return;
      }
      const bytes = wiggleGif(cap.views, cap.w, cap.h, wiggleOptions(prefs));
      const name = derivedName(it.name, null, 'gif', 'wiggle');
      saved(await api.addCopyBytes(it.itemId!, name, bytes, cap.w, cap.h), name, `(${(bytes.length / 1e6).toFixed(1)} MB) in this folder`);
    } catch (e) {
      setFlash(`Couldn't save the wiggle: ${errText(e)}`);
    } finally {
      setSavingWiggle(false);
    }
  };
  /** Turns one of the 3D switches on or off (checks for the depth pack first). */
  const toggleDepth = async (patch: Partial<ViewerSettings>, on: boolean, text: string) => {
    if (on) {
      const info = await depthPack(true);
      if (!info?.available) {
        setFlash(packText(info?.problem, NO_DEPTH_PACK));
        return;
      }
      setDepthPackOk(true);
    }
    saveViewerPrefs(patch);
    setFlash(text);
  };
  const toggleDepthMouse = async () => {
    const on = !prefs.depthMouse;
    if (on) {
      const info = await depthPack(true);
      if (!info?.available) {
        setFlash(packText(info?.problem, NO_DEPTH_PACK));
        return;
      }
      setDepthPackOk(true);
    }
    saveViewerPrefs({ depthMouse: on });
    setFlash(on ? `3D with the mouse on · move the mouse over the picture · strength in ${SETTINGS_3D}` : '3D with the mouse off');
  };
  const toggleSharp = async () => {
    if (prefs.depthSharp) return void toggleDepth({ depthSharp: false }, false, `${W.sharp.name} off`);
    const i = await sharpPack(true);
    if (!i?.available) return setFlash(i?.installed ? i.problem ?? NO_SHARP : NO_SHARP);
    await toggleDepth({ depthSharp: true }, true, depthAuto || prefs.depthMouse ? `${W.sharp.name} on` : `${W.sharp.name} on · turn on ${W.motion.name} or ${W.mouse.name} to see it`);
  };
  const toggleMotion = () => toggleDepth({ depthAuto: !depthAuto }, !depthAuto, `${W.motion.name} ${depthAuto ? 'off' : 'on'}`);
  /** The 3D settings window (shape, amount, speed…), from the 3D ▾ menu. */
  const [depthSettings, setDepthSettings] = useState(false);
  // Pictures only: a video's or GIF's effects are ticked in its own Prepare 3D window.
  const stillOnly = isVideo3d || animated ? 'pictures · this one: Prepare 3D' : item?.kind === 'image' || item?.kind === 'gif' ? undefined : 'pictures';
  /** The Prepare 3D window for the video or GIF on screen (with its own choices when it has 3D). */
  const [prepAsk, setPrepAsk] = useState<{ initial: Video3dChoices | null; name: string; items: ComponentProps<typeof Prepare3DDialog>['items'] } | null>(null);
  const prepEntry = (): MenuItem[] => {
    if (!item || item.itemId == null || !(isVideo3d || item.kind === 'gif')) return [];
    const id = item.itemId;
    const thing = isVideo3d ? 'video' : 'GIF';
    if (prepHere != null) {
      const now = prep.current?.id === id ? prep.current : null;
      if (now && prep.stopping) return [{ label: 'Stopping 3D preparing…', disabled: true, sepBefore: true, onSelect: () => {} }];
      return [{ label: prepHere > 0 ? `Preparing 3D… ${Math.round(prepHere * 100)} %` : 'Waiting to prepare 3D…', hint: now?.left != null ? `${aboutTime(now.left)} left · stop` : 'stop', sepBefore: true, onSelect: () => stopPrepare3dOf(id) }];
    }
    const idx = trackHere;
    const ask = () => setPrepAsk({ initial: idx?.choices ?? null, name: item.name, items: [{
      id, kind: isVideo3d ? 'video' : 'gif', name: item.name, width: depthNatural?.w ?? item.width, height: depthNatural?.h ?? item.height,
      durationMs: item.durationMs ?? (videoRef.current && Number.isFinite(videoRef.current.duration) ? videoRef.current.duration * 1000 : null) }] });
    if (idx && allPrepared(idx)) {
      return [{ label: `3D prepared · change what this ${thing} has…`, hint: 'its Prepare 3D', sepBefore: true, onSelect: ask }];
    }
    const label = idx ? `Finish preparing 3D for this ${thing}…` : `Prepare 3D for this ${thing}…`;
    return [{ label, hint: 'pick what it gets', sepBefore: true, onSelect: ask }];
  };
  const moving = depthAuto || !!prefs.depthMouse || depthWiggle;
  const seeIt = (text: string) => (moving ? text : `${text} · turn on ${W.motion.name}, ${W.mouse.name} or ${W.wiggle.name} to see it`);
  const toggleLook = async (patch: Partial<ViewerSettings>, on: boolean, text: string, fillHint = false) => {
    if (on && fillHint) {
      const fm = inpaintChoice(prefs);
      if (fm) {
        const fi = await inpaintPack(fm, true);
        if (!fi?.available) text = `${text} · ${noFillText(fm)}`;
      }
    }
    await toggleDepth(patch, on, text);
  };
  /** A 3D choice in the menu: its name, a few words, and the whole explanation when you point at it. */
  const entry = (w: Words, hint?: string) => ({ label: w.name, hint: hint ?? w.hint, title: w.text });
  /** The 3D ▾ menu: every 3D choice (the gentle motion and the mouse have a button beside it too), in groups. */
  const depthMenu = (): MenuItem[] => [
    // Motion.
    { ...entry(W.motion), checked: depthAuto, onSelect: () => void toggleMotion() },
    { ...entry(W.mouse), checked: !!prefs.depthMouse, onSelect: () => void toggleDepthMouse() },
    { ...entry(W.moving), checked: depthMoving,
      onSelect: () => void toggleDepth({ depthMoving: !depthMoving }, !depthMoving, depthMoving ? `${W.moving.name} off` : (depthAuto || prefs.depthMouse) ? `${W.moving.name} on` : `${W.moving.name} on · turn on ${W.motion.name} or ${W.mouse.name} to see it`) },
    { ...entry(W.beat, prefs.depthBeat && beat3d.bpm ? `${Math.round(beat3d.bpm)} BPM` : undefined), checked: !!prefs.depthBeat,
      onSelect: () => void toggleDepth({ depthBeat: !prefs.depthBeat }, !prefs.depthBeat, prefs.depthBeat ? `${W.beat.name} off` : `${W.beat.name} on · play some music (the 3D needs to be on too)`) },
    { ...entry(W.wiggle, stillOnly), checked: depthWiggle, disabled: !!stillOnly,
      onSelect: () => void toggleDepth({ depthWiggle: !depthWiggle }, !depthWiggle, depthWiggle ? `${W.wiggle.name} off` : `${W.wiggle.name} on · views and speed in ${SETTINGS_3D}`) },
    { ...entry(W.sharp, stillOnly), checked: !!prefs.depthSharp, disabled: !!stillOnly,
      onSelect: () => void toggleSharp() },
    { ...entry(W.smart, stillOnly), checked: !!prefs.depthSmart, disabled: !!stillOnly,
      onSelect: () => void toggleDepth({ depthSmart: !prefs.depthSmart }, !prefs.depthSmart, prefs.depthSmart ? `${W.smart.name} off` : depthAuto ? `${W.smart.name} on` : `${W.smart.name} on · turn on ${W.motion.name} to see it`) },
    { ...entry(W.auto, stillOnly), checked: !!prefs.depthAutoAmount, disabled: !!stillOnly,
      onSelect: () => void toggleDepth({ depthAutoAmount: !prefs.depthAutoAmount }, !prefs.depthAutoAmount, prefs.depthAutoAmount ? `${W.auto.name} off` : seeIt(`${W.auto.name} on`)) },
    // Subject.
    { ...entry(W.lift, stillOnly), checked: depthLift, disabled: !!stillOnly, sepBefore: true,
      onSelect: () => void toggleSubject({ depthLift: !depthLift }, !depthLift, depthLift ? `${W.lift.name} is off` : `${W.lift.name} is on · amount in ${SETTINGS_3D}`) },
    ...(depthLift && inVault && item?.kind === 'image' ? [{ label: savingSubject ? 'Saving the subject…' : 'Save subject as PNG', hint: 'next to the original', disabled: savingSubject, onSelect: () => void saveSubject() }] : []),
    { ...entry(W.subjectOnly, stillOnly), checked: depthSubjectOnly, disabled: !!stillOnly,
      onSelect: () => void toggleLayer({ depthSubjectOnly: !depthSubjectOnly }, !depthSubjectOnly, depthSubjectOnly ? '3D on the whole picture again' : seeIt(W.subjectOnly.name), { depth: true }) },
    // Looks.
    { ...entry(W.focus, stillOnly), checked: depthFocus, disabled: !!stillOnly, sepBefore: true,
      onSelect: () => void toggleDepth({ depthFocus: !depthFocus }, !depthFocus, depthFocus ? `${W.focus.name} off` : `${W.focus.name} on · what stays sharp and the focus pull in ${SETTINGS_3D}`) },
    // Edges and layers.
    { ...entry(W.crisp, stillOnly), checked: depthCrisp, disabled: !!stillOnly, sepBefore: true,
      onSelect: () => void toggleLook({ depthCrisp: !depthCrisp }, !depthCrisp, depthCrisp ? `${W.crisp.name} off` : seeIt(`${W.crisp.name} on`), true) },
    { ...entry(W.edges, stillOnly ?? (depthCrisp ? 'Crisp edges does it' : undefined)), checked: depthEdges3d, disabled: !!stillOnly || depthCrisp,
      onSelect: () => void toggleLayer({ depthEdges3d: !depthEdges3d }, !depthEdges3d, `${W.edges.name} ${depthEdges3d ? 'off' : 'on'}`, { depth: true }) },
    { ...entry(W.layered, stillOnly), checked: depthLayered, disabled: !!stillOnly,
      onSelect: () => void toggleLayer({ depthLayered: !depthLayered }, !depthLayered, depthLayered ? `${W.layered.name} off` : seeIt(`${W.layered.name} on`), { depth: true, fill: true }) },
    { ...entry(W.fillSharp, stillOnly ?? (fill ? undefined : 'needs MI-GAN or LaMa')), checked: !!prefs.depthFillSharp, disabled: !!stillOnly || !fill,
      onSelect: () => void toggleLook({ depthFillSharp: !prefs.depthFillSharp }, !prefs.depthFillSharp, prefs.depthFillSharp ? `${W.fillSharp.name} off` : depthCrisp || depthLayered ? `${W.fillSharp.name} on` : `${W.fillSharp.name} on · for ${W.layered.name} and ${W.crisp.name}`, true) },
    { ...entry(W.border, stillOnly), checked: depthBorder, disabled: !!stillOnly,
      onSelect: () => void toggleLook({ depthBorder: !depthBorder }, !depthBorder, depthBorder ? `${W.border.name} off` : seeIt(`${W.border.name} on · ${prefs.depthBorderUse === 'moves' ? 'bigger moves' : 'less zoom'}`), true) },
    ...(depthBorder && !stillOnly ? [{
      label: prefs.depthBorderUse === 'moves' ? 'Border: bigger moves' : 'Border: less zoom', hint: 'click to switch',
      onSelect: () => {
        const use = prefs.depthBorderUse === 'moves' ? 'zoom' : 'moves';
        saveViewerPrefs({ depthBorderUse: use });
        setFlash(use === 'moves' ? 'Border fill: bigger moves (the camera goes further)' : 'Border fill: less zoom (your framing is kept)');
      },
    }] : []),
    // Save.
    ...(depthWiggle && inVault && stillHere && item?.itemId != null ? [{
      label: savingWiggle ? 'Saving the wiggle…' : 'Save wiggle as GIF', sepBefore: true, disabled: savingWiggle || !depth3d,
      hint: depth3d ? `same folder · about ${wiggleMb()} MB` : 'needs the 3D on this picture',
      onSelect: () => void saveWiggle(),
    }] : []),
    ...prepEntry(),
    { label: '3D settings…', hint: 'shape, amounts, speed, models', sepBefore: true, onSelect: () => setDepthSettings(true) },
  ];
  /** Something in the 3D ▾ menu is on (the button shows it). */
  const depthMenuOn = depthAuto || !!prefs.depthMouse || depthMoving || !!prefs.depthBeat || depthLift || depthEdges3d || depthSubjectOnly || depthLayered
    || depthFocus || depthBorder || depthWiggle || depthCrisp;
  // ---- 3D photos (end) ------------------------------------------------------------------------

  // ---- video and GIF tools ------------------------------------------------------------------

  const seekTo = (t: number) => {
    const v = videoRef.current;
    if (!v) return;
    // From where it stood at its end, it plays on.
    if (v.ended) setPaused(false);
    // Stop just short of the end so a jump forward doesn't end the video.
    v.currentTime = Math.max(0, Math.min(Number.isFinite(v.duration) ? Math.max(0, v.duration - 0.05) : t, t));
    videoStart.current = v.currentTime;
    setTime((x) => ({ ...x, at: v.currentTime }));
  };
  const seekBy = (d: number) => {
    const v = videoRef.current;
    if (v) seekTo(v.currentTime + d);
  };
  const stepFrame = (dir: 1 | -1) => {
    if (isGif) {
      setPaused(true);
      imgRef.current?.step(dir);
      return;
    }
    const v = videoRef.current;
    if (!v) return;
    v.pause();
    const fd = frameDur.current || 1 / 30;
    seekTo(v.currentTime + dir * fd);
    setPaused(true);
  };
  const position = () => (isGif ? gifFrame.index : videoRef.current?.currentTime ?? 0);
  const setLoopPoint = (which: 'a' | 'b') => {
    const at = position();
    setLoop((l) => ({ ...l, [which]: at }));
    setFlash(`Loop ${which === 'a' ? 'start' : 'end'}: ${isGif ? `frame ${at + 1}` : preciseTime(at)}`);
  };
  const clearLoop = () => {
    setLoop(NO_LOOP);
    setFlash('Loop cleared');
  };
  const addBookmark = async () => {
    const v = videoRef.current;
    if (!v || item?.itemId == null) return;
    try {
      const id = await api.addBookmark(item.itemId, Math.round(v.currentTime * 1000), '');
      setBmFocus(id);
      setBmOpen(true);
      loadBookmarks();
    } catch (e) {
      setFlash(String(e));
    }
  };
  const saveFrame = async () => {
    if (!item || item.itemId == null) return;
    try {
      let blob: Blob | null;
      let name: string;
      if (isVideo && videoRef.current) {
        blob = await captureVideoFrame(videoRef.current, rot);
        name = derivedName(item.name, videoRef.current.currentTime, 'jpg');
      } else {
        blob = (await imgRef.current?.capture()) ?? null;
        name = derivedName(item.name, null, 'png', `frame ${gifFrame.index + 1}`);
      }
      if (!blob) throw new Error('Nothing to save yet.');
      saved(await api.addCopyBytes(item.itemId, name, new Uint8Array(await bytesOfBlob(blob))), name, 'in this folder');
    } catch (e) {
      setFlash(`Couldn't save the frame: ${errText(e)}`);
    }
  };

  // ---- rotating ---------------------------------------------------------------------------

  const canTurn = !!item && (isPicture || isVideo) && !failed && !mini;
  const rotate = (by: number) => {
    if (!canTurn) return;
    const next = turn(rot, by);
    setRot(next);
    setZoom(NO_ZOOM);
    setRect(null);
    const in3d = isVideo && track?.key === item.key && !!track.index;
    setFlash(next ? `${turnLabel(next)}${inVault ? ` · Save rotation keeps it${in3d ? ' (its prepared 3D has to be made again then)' : ''}` : ''}` : 'Back the right way round');
  };
  /** A new address for the same item, so the window reads its new file. */
  const freshSrc = (src: string) => `${src.split('?')[0]}?r=${Date.now()}`;
  /** Keeps the item turned `r` (default: as it shows now) in its own file; Ctrl+Z undoes it. */
  const saveTurn = async (r: Quarter = rot, it: PlayItem | null = item) => {
    if (!it || it.itemId == null || !r || rotSaving) return;
    const how = saveWay(it.kind, it.name);
    if (how.way === 'no') return setFlash(how.why);
    setRotSaving(true);
    setFlash('Saving the rotation…');
    try {
      const t = await saveRotation(it, r, (f) => setFlash(`Saving the rotation… ${Math.round(f * 100)}%`));
      const showAgain = (width: number | null, height: number | null) =>
        setOverrides((o) => ({ ...o, [it.key]: { ...o[it.key], src: freshSrc(it.src), width, height } }));
      showAgain(t.width, t.height);
      trackChanged(it.itemId!);
      noteItemsChanged(true);
      if (listRef.current?.current()?.key === it.key) setRot(0);
      kickThumbnails();
      kickFaceScanner();
      setFaceReload((n) => n + 1);
      pushUndo(`Saved the rotation of “${it.name}”`, async () => {
        await api.rotateUndo(t);
        showAgain(t.oldWidth, t.oldHeight);
        trackChanged(it.itemId!);
        noteItemsChanged(true);
        kickThumbnails();
        kickFaceScanner();
        setFaceReload((n) => n + 1);
      });
      lastTurn.current = peekUndo();
      setFlash(savedText(t));
    } catch (e) {
      setFlash(e instanceof RotateNote ? e.message : `Couldn't save the rotation: ${errText(e)}`);
    } finally {
      setRotSaving(false);
    }
  };
  // ---- the picture editor (ImageEditor.tsx): still pictures in the vault ----
  const canEdit = inVault && item?.kind === 'image' && !failed && !mini && !props.compact && !props.bare;
  const openEditor = (quarter: Quarter = 0) => {
    if (!canEdit || !item) return;
    setPaused(true);
    setMenu(null);
    setEditing({ quarter, item });
  };

  /** The video on screen as it is now, for a tool that opens on it (it waits meanwhile). */
  const forVideo = (open: (a: VideoAsk) => void) => {
    const v = videoRef.current;
    if (!item || item.itemId == null || !isVideo) return;
    setPaused(true);
    open({ item, id: item.itemId, at: time.at, dur: time.dur, loop, rot, width: v?.videoWidth ? turnedSize({ w: v.videoWidth, h: v.videoHeight }, rot).w : 480 });
  };

  /** Ctrl+Z in the viewer undoes a rotation saved here (other undo waits for the library). */
  const undoTurn = async () => {
    lastTurn.current = null;
    try {
      const label = await undoLast();
      if (label) setFlash(`Undone: ${label}`);
    } catch (e) {
      setFlash(`Couldn't undo: ${errText(e)}`);
    }
  };

  /** Items whose favourite or weight changed here (looked at again after an undo). */
  const touched = useRef(new Set<string>());
  /**
   * Ctrl+Z in the full viewer: undoes the last change, wherever it was made (favourite,
   * weight, delete, tags, a saved rotation…), and the viewer follows: an item that comes
   * back from the trash shows again, hearts and weights show as they are now.
   */
  const undoHere = async () => {
    let label: string | null;
    // A delete still on its way is what you want back.
    await Promise.allSettled([...deleting.current.values()]);
    try {
      label = await undoLast();
    } catch (e) {
      setFlash(`Couldn't undo: ${errText(e)}`);
      return;
    }
    lastTurn.current = null;
    if (!label) {
      setFlash('Nothing to undo');
      return;
    }
    setFlash(`Undone: ${label}`);
    await afterUndo(label);
  };
  /** Ctrl+Y in the full viewer: what was undone last, done again; the viewer follows the same way. */
  const redoHere = async () => {
    try {
      const r = await redoLast();
      setFlash(redoText(r));
      if (r?.done) await afterUndo(null);
    } catch (e) {
      setFlash(`Couldn't do it again: ${errText(e)}`);
    }
  };
  /** After an undo (here or in multi-screen): what came back shows again, what went away leaves, hearts and weights follow. */
  const afterUndo = async (label: string | null) => {
    noteItemsChanged(); // the library loads again when the viewer closes
    setInfoReload((n) => n + 1);
    const p = listRef.current;
    if (!p) return;
    const now = p.current();
    const keys = new Set([...gone.current, ...touched.current, ...(now ? [now.key] : [])]);
    const looked = await Promise.all([...keys].map(async (key) => {
      const it = allItems().find((x) => x.key === key);
      return it?.itemId != null ? { key, it, full: await api.getItem(it.itemId).catch(() => null) } : null;
    }));
    if (listRef.current !== p) return;
    const patch: Record<string, Partial<PlayItem>> = {};
    const back: string[] = [];
    const left: string[] = [];
    for (const x of looked) {
      if (!x?.full) continue;
      const inTrash = x.full.deletedAt != null;
      if (gone.current.has(x.key) && !inTrash) {
        gone.current.delete(x.key);
        back.push(x.key);
        touched.current.add(x.key); // (Ctrl+Y may take it away again)
      } else if (!gone.current.has(x.key) && inTrash) {
        // Undoing took it away (e.g. a copy made here): it leaves the list like a delete.
        gone.current.add(x.key);
        left.push(x.key);
      }
      patch[x.key] = { favourite: x.full.favourite, weight: x.full.weight };
      x.it.weight = x.full.weight; // the play order uses it right away
    }
    setOverrides((o) => {
      const n = { ...o };
      for (const [k, v] of Object.entries(patch)) n[k] = { ...n[k], ...v };
      return n;
    });
    if (back.length || left.length) {
      for (const k of left) p.remove(k);
      // What came back shows again; everything else of the round stays as it was.
      for (const k of back) p.insert(k, notGone());
      setGoneCount(gone.current.size);
      if (!p.length) return props.onClose?.();
      setFailed(false);
      setCur(p.current());
      for (const x of looked) if (x && (back.includes(x.key) || left.includes(x.key))) props.onGone?.(x.it, left.includes(x.key));
      if (back.length && label) setFlash(`Undone: ${label} · it's back`);
    }
  };

  const set = (patch: Partial<PlaybackSettings>) => {
    if (isAudio && ('muted' in patch || 'volume' in patch)) {
      const off = patch.muted ?? song.muted;
      const v = patch.volume ?? song.volume;
      const next = { muted: off, volume: off || 'volume' in patch ? v : unmuteVolume(v) };
      setSong(next);
      saveVolume(next.volume);
      return;
    }
    const next = { ...s, ...patch };
    // Turning sound on at volume 0 starts at 20%. (Dragging the slider itself to 0 stays 0.)
    if (patch.muted === false && !('volume' in patch)) next.volume = unmuteVolume(next.volume);
    if ('muted' in patch || 'volume' in patch) rememberSound(next.muted, next.volume);
    onSettings(next);
  };
  const toggleSlideshow = () => {
    if (slideshow && !paused) setSlideshow(false);
    else {
      setSlideshow(true);
      setPaused(false);
    }
  };
  const cycleRepeat = () => set({ repeat: ({ off: 'all', all: 'one', one: 'off' } as Record<Repeat, Repeat>)[s.repeat] });
  const changeSpeed = (speed: number) => {
    set({ speed });
    setFlash(speed === 1 ? 'Normal speed' : `Speed ${speed}×`);
  };
  /** ↑ / ↓: a step louder or softer. */
  const changeVolume = (dir: 1 | -1) => {
    if (beatQuiet) return setFlash('Slideshow videos stay muted while the slideshow follows the beat');
    const v = volumeStep(sound.volume, dir);
    // Louder turns the sound on; softer leaves it off.
    const off = dir > 0 ? false : sound.muted;
    set({ volume: v, muted: off });
    setFlash(`Volume ${Math.round(v * 100)} %${off ? ' (muted)' : ''}`);
  };

  useImperativeHandle(props.ref, () => ({
    setPaused: (p: boolean) => setPaused(p),
    isPaused: () => paused,
    next: () => go('next'),
    prev: () => go('prev'),
    toggleMute: () => set({ muted: !sound.muted }),
    favourite: () => favouriteKey(),
    undone: () => void afterUndo(null),
    restart: () => {
      const p = listRef.current;
      const first = p?.first();
      if (!p || !first) return;
      travel.current = 'next';
      setFailed(false);
      setCur(first);
    },
    mediaRect: () => {
      const st = stageRef.current?.getBoundingClientRect();
      if (!st || !drawn) return null;
      const c = clipBox(drawn, st.width, st.height);
      return c.width > 0 && c.height > 0 ? { left: st.left + c.left, top: st.top + c.top, width: c.width, height: c.height } : null;
    },
  }));

  // Controls fade out while watching and come back when the mouse moves.
  const allowControls = !props.clean || props.controlsOnMouse !== false;
  const poke = useCallback(() => {
    if (!allowControls) return;
    setControls(true);
    if (hideTimer.current) clearTimeout(hideTimer.current);
    hideTimer.current = setTimeout(() => setControls(false), 2500);
  }, [allowControls]);
  useEffect(() => {
    if (props.clean) setControls(false);
    else poke();
    return () => {
      if (hideTimer.current) clearTimeout(hideTimer.current);
    };
  }, [props.clean]); // eslint-disable-line react-hooks/exhaustive-deps

  // Keyboard shortcuts.
  useEffect(() => {
    if (!props.keys) return;
    const onKey = (e: KeyboardEvent) => {
      // The play bar and volume sliders don't keep the keys: Space, arrows etc. work after clicking them.
      const tgt = e.target as HTMLElement;
      if (tgt instanceof HTMLInputElement && tgt.type === 'range' && tgt.closest('.player') && !tgt.closest('[role=dialog], .modal, .popover')) {
        if (!['Tab'].includes(e.key)) tgt.blur();
      } else if (tgt.closest('input, textarea, select, [role=dialog]')) return;
      if (menu || editing) return; // the right-click menu and the picture editor handle their own keys
      // A dialog, menu or dropdown open over the viewer has the keys (keylayers.ts).
      if (props.keysMine && !props.keysMine()) return;
      const k = e.key.toLowerCase();
      const timed = isVideo || isGif;
      if ((e.ctrlKey || e.metaKey) && k === 'z' && !e.shiftKey) {
        if (props.undoAll) {
          e.preventDefault();
          if (!e.repeat) void undoHere();
        } else if (lastTurn.current && peekUndo() === lastTurn.current) {
          e.preventDefault();
          if (!e.repeat) void undoTurn();
        }
        return;
      }
      if (isRedoKey(e)) {
        if (!props.undoAll) return;
        e.preventDefault();
        if (!e.repeat) void redoHere();
        return;
      }
      if (k === 'r' && !e.ctrlKey && !e.altKey && !e.metaKey && (canEdit || canTurn)) {
        // Still pictures turn in the picture editor (saved as a copy, or to the original).
        if (canEdit) openEditor(e.shiftKey ? 3 : 1);
        else rotate(e.shiftKey ? -1 : 1);
        poke();
        return;
      }
      if (k === 'e' && !e.ctrlKey && !e.altKey && !e.metaKey && canEdit) {
        e.preventDefault();
        openEditor();
        return;
      }
      // Reading: Space and Page Down go on, as in every reader. (While a slideshow runs, Space stops it.)
      const step = !isDoc || e.ctrlKey || e.altKey || e.metaKey ? null
        : k === 'pagedown' || (k === ' ' && !slideshow && !e.shiftKey) ? 1 : k === 'pageup' || (k === ' ' && !slideshow) ? -1
          : k === 'arrowdown' ? 0.12 : k === 'arrowup' ? -0.12 : k === 'home' ? -Infinity : k === 'end' ? Infinity : null;
      if (step != null) {
        e.preventDefault();
        const el = stageRef.current?.querySelector<HTMLElement>('.doc-scroll');
        if (!el) return;
        // (A page keeps a little of the one before; the bars above and below cover some of it.)
        const top = Number.isFinite(step) ? el.scrollTop + step * Math.max(80, el.clientHeight - 200) : step > 0 ? el.scrollHeight : 0;
        el.scrollTo({ top, behavior: e.repeat || !Number.isFinite(step) ? 'auto' : 'smooth' });
        return;
      }
      if (k === ' ') {
        e.preventDefault();
        if (e.ctrlKey) go('next');
        else if (e.shiftKey) go('prev');
        else if ((timed || isAudio) && !slideshow) setPaused((p) => !p);
        else toggleSlideshow();
      } else if (e.altKey && (k === 'arrowleft' || k === 'arrowright')) {
        // Alt+← is "back" everywhere: it leaves the viewer (Alt+→ does nothing here).
        if (k === 'arrowleft') {
          e.preventDefault();
          props.onClose?.();
        }
        return;
      } else if (k === 'arrowright' || k === 'arrowleft') {
        const dir = k === 'arrowright' ? 1 : -1;
        e.preventDefault();
        if (e.ctrlKey && timed) stepFrame(dir);
        else if (isVideo) {
          // At the very end, → goes on to the next item; at the very start, ← to the previous one.
          const v = videoRef.current;
          const d = v && Number.isFinite(v.duration) ? v.duration : 0;
          if (v && dir > 0 && (v.ended || (d > 0 && v.currentTime >= d - 0.3))) go('next');
          else if (v && dir < 0 && v.currentTime <= 0.3) go('prev');
          else seekBy(dir * (e.shiftKey ? prefs.seekBigSeconds : prefs.seekSeconds));
        } else go(dir > 0 ? 'next' : 'prev');
      } else if (k === 'a' && timed && !e.ctrlKey) setLoopPoint('a');
      else if (k === 'b' && timed && !e.ctrlKey) setLoopPoint('b');
      else if (k === 'x' && timed && !e.ctrlKey) clearLoop();
      else if (k === 'k' && isVideo && inVault) addBookmark();
      else if (k === 's' && (isVideo || isGif) && inVault && !e.ctrlKey) saveFrame();
      else if (k === 'p' && !e.ctrlKey) {
        saveViewerPrefs({ smoothZoom: !prefs.smoothZoom });
        setFlash(prefs.smoothZoom ? 'Crisp pixels when zoomed in' : 'Smooth when zoomed in');
      } else if (k === '?') setHelp(true);
      else if (k === 'i' && infoAllowed && !e.ctrlKey && !e.altKey && !e.metaKey) toggleInfo();
      else if (k === 'm' && props.onMinimize && !e.shiftKey && !e.ctrlKey) props.onMinimize();
      else if (k === 'm') set({ muted: !sound.muted });
      else if (k === 'f' && !e.ctrlKey && !e.altKey && !e.metaKey) {
        if (!e.repeat) favouriteKey();
      } else if (k === 't' && !e.ctrlKey && !e.altKey && !e.metaKey && infoAllowed && item?.itemId != null && props.onFavourite) {
        if (!e.repeat) setTagging({ ids: [item.itemId], name: item.name });
      } else if (k === 'f11') {
        e.preventDefault();
        if (!e.repeat) props.onFullscreen?.();
      } else if ((k === 'arrowup' || k === 'arrowdown') && (isVideo || isAudio) && !e.ctrlKey && !e.altKey && !e.shiftKey) {
        e.preventDefault();
        changeVolume(k === 'arrowup' ? 1 : -1);
      } else if (isVideo && speedKey(e)) changeSpeed(stepSpeed(s.speed, speedKey(e)!));
      else if (k === '1' && !e.ctrlKey && !e.altKey && !e.metaKey) {
        if (isDoc) setDocZoom(1);
        else realSize();
      } else if (k === '0') {
        setZoom(NO_ZOOM);
        setDocZoom(1);
      } else if (k === '+' || k === '=' || k === '-') {
        const f = k === '-' ? 1 / 1.25 : 1.25;
        if (isDoc) setDocZoom((d) => Math.min(6, Math.max(0.3, d * f)));
        else {
          const st = stageSize();
          zoomAt(st.w / 2, st.h / 2, f);
        }
      } else if (k === 'delete' && inVault && !e.ctrlKey && !e.altKey && !e.shiftKey && !props.compact) {
        e.preventDefault();
        // Held down, it would go on through the folder; and never one you haven't seen yet.
        const left = justLeft();
        if (e.repeat) return;
        if (left) deleteCurrent(left);
        else if (itemShown) deleteCurrent();
      } else if (k === 'escape' && bmOpen) setBmOpen(false);
      else if (k === 'escape' && (rect || zoomed)) {
        setRect(null);
        setZoom(NO_ZOOM);
      } else if (k === 'escape' || k === 'backspace') props.onClose?.();
      else return;
      poke();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });

  const index = listRef.current?.index() ?? -1;
  const total = props.items.length + madeHere.current.length - goneCount;
  const orderLabel = ORDERS.find((o) => o.id === s.order)?.label ?? '';
  const orderItems = ORDERS.map((o) => ({ label: o.label, hint: o.hint, checked: o.id === s.order, onSelect: () => set({ order: o.id as Order }) }));
  const showUi = controls && allowControls;
  const anim = s.transition === 'fade' ? 'fade-in' : undefined;
  const pixelVideo = !prefs.smoothZoom && zoomedIn;
  // Shows the playable copy here when it is in the list being viewed; otherwise says where it is.
  const openPhoneCopy = (id: number) => {
    const key = `v${id}`;
    const p = listRef.current;
    const n = p && props.items.some((x) => x.key === key) ? p.jump(key) : null;
    if (n?.key === key) {
      setFailed(false);
      setCur(n);
    } else setFlash(`Its playable copy, ${item ? copyName(item) : 'a copy'}, is in the same folder.`);
  };
  // The music player's buttons reach this render's state (it is memoised below).
  const audioActs = useRef({ go: (_d: 'next' | 'prev', _auto?: boolean) => {}, pause: (_p: boolean) => {}, sound: (_p: { volume?: number; muted?: boolean }) => {} });
  audioActs.current = { go: (d, auto) => go(d, auto), pause: (p) => setPaused(p), sound: (x) => set(x) };
  const media = useMemo(() => {
    if (!item) return null;
    if (phoneOrig)
      return (
        <div className="media-failed phone-orig-view">
          <span className="phone-orig-type">{typeBadge(item)}</span>
          <span>This is the original, kept exactly as it came. Media Vault can't show this kind of file itself.</span>
          {phoneCopy != null ? (
            <button type="button" className="btn btn-primary" onPointerDown={(e) => e.stopPropagation()}
              onClick={(e) => {
                e.stopPropagation();
                openPhoneCopy(phoneCopy);
              }}>Open the viewable copy</button>
          ) : phoneCopy === null ? (
            <span className="faint">No viewable copy of it yet: right-click it in the library, “Make a viewable copy”.</span>
          ) : null}
        </div>
      );
    if (failed)
      return (
        <div className="media-failed">
          <BrokenIcon size={32} />
          <span>{item.name} can't be shown{item.kind === 'video' ? ' (unsupported video format, e.g. HEVC)' : ''}.{item.kind === 'image' || item.kind === 'gif' ? failedWhy.current && ` ${failedWhy.current}` : ''}</span>
        </div>
      );
    if (item.kind === 'video')
      return (
        <video key={item.key} ref={videoHere} className={`media ${anim ?? ''}`}
          style={{ objectFit: cssFit(s.fit), imageRendering: pixelVideo ? 'pixelated' : undefined, ...turnedStyle(rot, stageWH.w, stageWH.h) }}
          src={item.src} autoPlay={!halted} crossOrigin="anonymous" loop={keepOne}
          playsInline preload="auto" onLoadedMetadata={() => vh.current.meta()} onTimeUpdate={() => vh.current.time()} onEnded={() => vh.current.end()}
          onLoadedData={() => vh.current.shown()} onError={() => setFailed(true)} />
      );
    if (item.kind === 'audio')
      return (
        <AudioView key={item.key} src={item.src} name={item.name} ext={extOfName(item.name)} paused={halted} again={audioAgain}
          volume={volume} muted={muted} onVolume={(v) => audioActs.current.sound({ volume: v, muted: false })} onMuted={(m) => audioActs.current.sound({ muted: m })}
          onPausedChange={(p) => audioActs.current.pause(p)} onPrev={() => audioActs.current.go('prev')} onNext={() => audioActs.current.go('next')}
          onEnded={() => audioActs.current.go('next', true)} onError={() => setFailed(true)} />
      );
    if (item.kind === 'file') return <FileView key={item.key} name={item.name} ext={extOfName(item.name)} size={item.size ?? null} />;
    if (item.kind === 'text') return <TextView key={item.key} src={item.src} zoom={docZoom} onError={() => setFailed(true)} />;
    if (item.kind === 'pdf') {
      // (Opened by hand in the viewer: at the page you were on. A slideshow starts each one at its first page.)
      const id = preloads && !slideshow ? item.itemId : null;
      return <PdfView key={item.key} src={item.src} zoom={docZoom} onError={() => setFailed(true)} item={id} onPage={id != null ? (n, of) => notePdfPage(id, n, of) : undefined} />;
    }
    return null;
  }, [item?.key, item?.src, failed, phoneCopy, s.fit, s.transition, audioAgain, docZoom, pixelVideo, keepOne, rot, rot ? stageWH.w : 0, rot ? stageWH.h : 0, isAudio && halted, isAudio ? volume : 0, isAudio && muted]); // eslint-disable-line react-hooks/exhaustive-deps

  const fav = item?.favourite ?? false;
  /** F: favourite. It used to be full screen, so the first time it says where that went. */
  const favouriteKey = () => {
    const first = firstFavouriteKey();
    if (!item) return;
    const it = justLeft() ?? item;
    if (it.itemId == null || !props.onFavourite) setFlash(first ? 'F marks favourites (of things in the vault) · full screen is F11' : 'Only things in the vault can be favourites');
    else toggleFavourite(first ? ' · full screen is F11 now' : '', it);
  };
  const toggleFavourite = (also = '', about: PlayItem | null = item) => {
    if (!about || !props.onFavourite) return;
    const it = { ...about, ...overrides[about.key] };
    const on = !it.favourite;
    touched.current.add(it.key);
    setOverrides((o) => ({ ...o, [it.key]: { ...o[it.key], favourite: on } }));
    Promise.resolve(props.onFavourite(it, on)).then(() => setFlash(`${on ? 'Added' : 'Removed'} “${it.name}” ${on ? 'to' : 'from'} favourites${also || ' · Ctrl+Z undoes it'}`)).catch((e) => {
      setOverrides((o) => ({ ...o, [it.key]: { ...o[it.key], favourite: !on } }));
      setFlash(`Couldn't change the favourite: ${errText(e)}`);
    });
  };
  const changeWeight = (w: number) => {
    if (!item || !props.onWeight) return;
    const it = item;
    const was = weight;
    touched.current.add(it.key);
    setOverrides((o) => ({ ...o, [it.key]: { ...o[it.key], weight: w } }));
    if (cur) cur.weight = w; // the play order uses the new weight right away
    Promise.resolve(props.onWeight(it, w, was)).catch((e) => {
      setOverrides((o) => ({ ...o, [it.key]: { ...o[it.key], weight: was } }));
      if (cur) cur.weight = was;
      setFlash(`Couldn't change how often it comes up: ${errText(e)}`);
    });
  };
  /** Tags have the viewer's own window (T): the slideshow waits for it and the info panel follows. */
  const ownTags = infoAllowed && !!props.onFavourite;
  // The library's actions for the right-click menu (itemmenu.ts), asked for when it opens.
  const [libMenu, setLibMenu] = useState<MenuItem[]>([]);
  useEffect(() => {
    setLibMenu([]);
    if (!menu || item?.itemId == null) return;
    let live = true;
    // Left out: what the viewer does itself (open, slideshow, favourite, weight) and what would leave it.
    libraryItemMenu(item.itemId, ['open', 'play', 'showFolder', 'fav', 'weight', 'delete', 'similar', 'why', 'museum', 'river', 'speed', 'duel', ...(ownTags ? ['tags'] : [])])
      .then((m) => live && setLibMenu(m));
    return () => {
      live = false;
    };
  }, [menu, item?.itemId]); // eslint-disable-line react-hooks/exhaustive-deps
  const way = item ? saveWay(item.kind, item.name) : null;
  const saveTip = way?.way === 'no' ? way.why : way?.way === 'jpeg' ? 'Keep it turned this way, without touching the picture itself (Ctrl+Z undoes it)'
    : way?.way === 'video' ? 'Keep it turned this way, without re-encoding the video (Ctrl+Z undoes it)' : 'Keep it turned this way (Ctrl+Z undoes it)';
  const weight = item?.weight ?? 1;
  const timeline = !props.compact && isGif && gifCount > 1 ? (
    <GifBar at={gifAt} subs={gifSubs.current} count={gifCount} onSeek={(i) => { setPaused(true); imgRef.current?.seek(i); }} loop={loop} />
  ) : isVideo && time.dur > 0 ? (
    <PositionBar at={time.at} dur={time.dur} onSeek={seekTo} bookmarks={props.compact ? [] : bookmarks} loop={props.compact ? NO_LOOP : loop}
      suffix={s.videoMaxSeconds > 0 && slideshow && !keepOne ? ` · max ${formatTime(s.videoMaxSeconds * 1000)}` : ''}
      hover={props.compact ? undefined : {
        strip: item?.preview && item.itemId != null ? previewUrl(item.itemId) : null,
        aspect: vidSize ? vidSize.w / vidSize.h : 16 / 9,
      }} />
  ) : null;

  const muteKey = props.onMinimize ? 'Shift+M' : 'M';
  // Beat sync status: a tiny level meter and the tempo.
  const beatProblem = beatStatusText(beat);
  const beatBadge = s.beatSync && slideshow && !keepOne && (
    <span className={`beat-badge${beatProblem.problem && !paused ? ' problem' : ''}`} title={beatProblem.problem ? beatProblem.text : 'The slideshow follows the music playing on your computer'}>
      <BeatMeter live={beat.live} />
      {paused ? 'Beat sync paused' : beatProblem.problem ? "Beat sync can't hear anything (see Slideshow ▾)" : beat.silent || !beat.bpm ? 'Listening… play some music on your computer' : `♪ ${Math.round(beat.bpm)} BPM`}
    </span>
  );

  // Pictures and videos can have a soft glow of themselves around them.
  const ambient = prefs.ambient && !props.compact && !failed && !!item?.thumb && (isPicture || isVideo);

  const miniControls = props.mini && (
    <div className="p-mini" onPointerDown={(e) => e.stopPropagation()}>
      <div className="p-mini-row">
        <button type="button" className="pbtn" aria-label={halted ? 'Play' : 'Pause'} title={halted ? 'Play' : 'Pause'}
          onClick={() => setPaused((p) => !p)}>{halted ? <PlayIcon size={14} /> : <PauseIcon size={14} />}</button>
        <button type="button" className="pbtn" aria-label="Next" title="Next" onClick={() => go('next')}><NextIcon size={14} /></button>
        <button type="button" className="pbtn" aria-label={muted ? 'Sound on' : 'Mute'} title={muted ? 'Sound on' : 'Mute'}
          onClick={() => set({ muted: !sound.muted })}>{muted ? <MuteIcon size={14} /> : <SoundIcon size={14} />}</button>
        <span className="p-mini-name ellipsis">{item?.name}</span>
        <button type="button" className="pbtn" aria-label="Back to the full view" title="Back to the full view" onClick={props.mini.onExpand}><ExpandIcon size={14} /></button>
        <button type="button" className="pbtn" aria-label="Close the mini player" title="Close" onClick={props.mini.onClose}><CloseIcon size={12} /></button>
      </div>
      {isVideo && time.dur > 0 ? (
        <div className="p-mini-bar" role="slider" aria-label="Position" aria-valuemin={0} aria-valuemax={Math.round(time.dur)} aria-valuenow={Math.round(time.at)}
          onClick={(e) => {
            const r = e.currentTarget.getBoundingClientRect();
            seekTo(((e.clientX - r.left) / Math.max(1, r.width)) * time.dur);
          }}>
          <span style={{ width: `${Math.min(100, (time.at / time.dur) * 100)}%` }} />
        </div>
      ) : total > 1 && listRef.current && listRef.current.index() >= 0 ? (
        <div className="p-mini-bar static" aria-hidden="true">
          <span style={{ width: `${((listRef.current.index() + 1) / total) * 100}%` }} />
        </div>
      ) : null}
    </div>
  );

  /** The top of View ▾: fit or fill, the glow around the picture, face boxes. */
  const viewMenu: MenuItem[] = [
    { label: 'Fit', hint: 'the whole picture', checked: s.fit === 'contain', onSelect: () => set({ fit: 'contain' }) },
    { label: 'Fill', hint: 'crops the edges', checked: s.fit === 'cover', onSelect: () => set({ fit: 'cover' }) },
    { label: 'Original size', hint: 'never made bigger', checked: s.fit === 'original', onSelect: () => set({ fit: 'original' }) },
    { label: 'Blurred background', hint: 'around Fit and Original size', checked: !!s.blurBg, disabled: s.fit === 'cover', onSelect: () => set({ blurBg: !s.blurBg }) },
    { label: 'Speed ramp', hint: 'videos: slow-mo and fast in waves', checked: !!s.speedRamp, sepBefore: true, onSelect: () => set({ speedRamp: !s.speedRamp }) },
    { label: 'Soft glow around', hint: 'instead of black', checked: !!prefs.ambient, sepBefore: true, onSelect: () => saveViewerPrefs({ ambient: !prefs.ambient }) },
    ...lookMenuItems(s, set),
    ...(faceCapable ? [{ label: 'Face boxes', hint: 'boxes around faces', checked: prefs.faceBoxes, onSelect: () => setFaceBoxes(!prefs.faceBoxes) }] : []),
  ];

  const speedItems = (): MenuItem[] => SPEEDS.map((sp) => ({ label: `${sp}×`, hint: sp === 1 ? 'normal' : undefined, checked: sp === s.speed, onSelect: () => changeSpeed(sp) }));
  const speedButton = (
    <Dropdown up className={`btn btn-sm glass${s.speed !== 1 ? ' accent-soft' : ''}`} label={`${s.speed}× ▾`} ariaLabel={`Playback speed: ${s.speed}×`}
      title="Playback speed ([ slower, ] faster)" items={speedItems} />
  );

  const timedTools = (isVideo || isGif) && !failed && (
    <>
      <span className="vsep" />
      <button type="button" className="pbtn" aria-label="One frame back" title="One frame back (Ctrl+←)" onClick={() => stepFrame(-1)}><FrameBackIcon /></button>
      <button type="button" className="pbtn" aria-label="One frame forward" title="One frame forward (Ctrl+→)" onClick={() => stepFrame(1)}><FrameNextIcon /></button>
      <div className="ab-group" role="group" aria-label="A–B loop">
        <LoopIcon size={14} />
        <button type="button" className={`ab${loop.a != null ? ' on' : ''}`} title="Loop start here (A)" onClick={() => setLoopPoint('a')}>A</button>
        <button type="button" className={`ab${loop.b != null ? ' on' : ''}`} title="Loop end here (B)" onClick={() => setLoopPoint('b')}>B</button>
        {(loop.a != null || loop.b != null) && (
          <button type="button" className="ab" title="Clear the loop (X)" aria-label="Clear the loop" onClick={clearLoop}><CloseIcon size={10} /></button>
        )}
      </div>
      {inVault && isVideo && (
        <div className="bm-wrap">
          <button type="button" className={`pbtn bm-toggle${bmOpen ? ' on' : ''}`} aria-label="Bookmarks" title="Bookmarks (K adds one here)"
            onClick={() => { setBmFocus(null); setBmOpen((o) => !o); }}>
            <BookmarkIcon />{bookmarks.length > 0 && <small>{bookmarks.length}</small>}
          </button>
          {bmOpen && (
            <BookmarksPanel list={bookmarks} at={time.at} focusId={bmFocus} onAdd={addBookmark} onChange={loadBookmarks}
              onJump={(ms) => seekTo(ms / 1000)} onClose={() => setBmOpen(false)} />
          )}
        </div>
      )}
      {inVault && (
        <button type="button" className="pbtn" aria-label="Save this frame as a picture" title="Save this frame as a picture (S)" onClick={saveFrame}><CameraIcon /></button>
      )}
      {inVault && isVideo && (
        <button type="button" className="pbtn" aria-label="Make a GIF" title="Make a GIF from part of this video" onClick={() => forVideo(setGifMaker)}><GifIcon /></button>
      )}
      {inVault && isVideo && (
        <button type="button" className="pbtn" aria-label="Save part as MP4" title="Save part of this video (the A–B loop) as an MP4 with its sound"
          onClick={() => forVideo(setMp4Cut)}><Mp4Icon /></button>
      )}
      {inVault && isVideo && (
        <button type="button" className="pbtn" aria-label="Find the best frames" title="Find the best frames: the sharpest, best-lit moments, to save as pictures"
          onClick={() => forVideo(setBestFrames)}><BestFramesIcon /></button>
      )}
    </>
  );

  return (
    <div ref={rootRef} className={`player${props.compact ? ' compact' : ''}${showUi && !mini ? '' : ' idle'}${mini ? ' mini' : ''}${ambient ? ' ambient' : ''}${blurOn ? ' blurbg' : ''}`}
      style={{ ['--fade-ms' as string]: `${fadeMs}ms` }}
      onMouseMove={poke} onMouseDown={poke}>
      {ambient && item?.thumb && <div key={item.key} className="ambient-glow" style={{ backgroundImage: `url("${item.thumb}")` }} aria-hidden="true" />}
      {blurOn && item && (
        <BlurBackdrop key={item.key} kind={isVideo ? 'video' : isGif ? 'gif' : 'image'} src={item.src} thumb={item.thumb} video={videoRef} running={!halted} />
      )}
      <div ref={stageRef} style={area ? { left: area.x, top: area.y, width: area.w, height: area.h } : undefined}
        className={`stage${area ? ' fit-area' : ''}${isDoc ? ' doc' : ''}${zoomedIn ? ' zoomed' : ''}${tx.film ? ' tx-film' : ''}${edgeHover ? ' at-edge' : ''}`} onPointerDown={onStagePointerDown}
        onPointerMove={onStageHover} onPointerLeave={() => edgeHover && setEdgeHover(null)}
        onContextMenu={(e) => {
          e.preventDefault();
          if (panMoved.current) {
            panMoved.current = false;
            return;
          }
          if ((canTurn || inVault) && !props.compact) setMenu({ x: e.clientX, y: e.clientY });
        }}>
        {tx.below}
        {isDoc ? media : (
          <div ref={txRef} className="tx-layer">
          <div ref={kbRef} className="kb-layer">
            {isPicture && item && !failed ? (
              <ImageStage key={item.key} ref={imgRef} src={item.src} kind={isGif ? 'gif' : 'image'} name={item.name} fit={s.fit} zoom={zoom} rot={rot}
                size={item.width && item.height ? { w: item.width, h: item.height } : null}
                prefs={prefs} paused={halted} className={anim}
                onInfo={(i) => { shownStep(); setImgInfo(i); setShownKey(item.key); }} onFrame={(i, n) => setGifFrame({ index: i, count: n })}
                onFrameImage={depth3d && animated ? (img, i) => gifFeed.emit(img as unknown as TexImageSource, i) : undefined} onError={(why) => { failedWhy.current = why ?? null; setFailed(true); }} />
            ) : (
              <div className="zoom-layer" style={{ transform: `translate(${zoom.x}px, ${zoom.y}px) scale(${zoom.s})` }}>{media}</div>
            )}
            {lookBox && item && drawn && (
              <MediaLooks key={`look:${item.key}`} mirror={lookMirror} echo={lookEcho} rot={rot} W={stageWH.w} H={stageWH.h} area={lookBox}
                running={!halted} live={isVideo || animated}
                source={() => {
                  if (isVideo) return videoRef.current ? { el: videoRef.current, box: drawn } : null;
                  const cv = kbRef.current?.querySelector<HTMLCanvasElement>('.image-stage canvas.media-canvas');
                  if (cv) return { el: cv, box: null };
                  const im = kbRef.current?.querySelector<HTMLImageElement>('.image-stage img.media');
                  return im ? { el: im, box: drawn } : null;
                }} />
            )}
            {/* 3D photos (begin) */}
            {splatHere && item && depthNatural && (() => {
              const map = knownDepth(item.src);
              const smart = prefs.depthSmart && map ? smartMove(map, depthNatural.w, depthNatural.h) : null;
              return (
                <Splat3D key={`splat:${item.key}`} scene={splatHere} natural={depthNatural} fit={s.fit} halted={(slideshow ? halted : !!props.hold) || !depthMotion}
                  amount={(prefs.depthAmount ?? 1) * (prefs.depthAutoAmount && map ? autoStrength(map, true) : 1)}
                  mouse={depthByMouse ? { react: prefs.depthReact ?? 1 } : undefined}
                  motion={{ shape: smart?.shape ?? motionChoice(prefs.depthShape), amount: (prefs.depthMotion ?? 1) * (smart?.amount ?? 1), speed: (prefs.depthSpeed ?? 1) * (smart?.speed ?? 1) }}
                  onLive={(ok) => setSplatLive(ok ? item.key : '')} />
              );
            })()}
            {depth3d && item && depthNatural && splatLive !== item.key && (
              <Depth3D key={`3d:${item.key}:${depthByMouse ? 'mouse' : 'motion'}:${depthModelKey}:${depthMotion || !subjectOn ? 'depth' : 'flat'}`} src={item.src} natural={depthNatural} fit={s.fit}
                subject={subjectOn ? { lift: depthLift ? effectAmount(prefs.depthLiftAmount) : 0 } : look && look.lift > 0 ? { lift: look.lift } : undefined}
                subjectModel={subjectModelKey} depth={depthMotion || !subjectOn}
                layers={layersHere ? {
                  edges: depthEdges3d ? edgesStrength(prefs.depthEdgesStrength) : 0,
                  subjectOnly: depthSubjectOnly,
                  layered: depthLayered ? { model: inpaintChoice(prefs) } : null,
                } : look ? {
                  // (Sharper edges are in the video's saved depth already.)
                  edges: 0,
                  subjectOnly: look.subjectOnly,
                  layered: look.layered ? { model: '' } : null,
                } : undefined}
                amount={animated || isVideo3d ? prefs.depthMovingAmount ?? 0.6 : prefs.depthAmount ?? 1}
                mouse={depthByMouse ? { react: prefs.depthReact ?? 1 } : undefined}
                video={isVideo3d ? { ref: videoRef } : undefined}
                frames={animated ? gifFeed : undefined}
                track={trackHere && item.itemId != null && (isVideo3d || animated) ? { item: item.itemId, index: trackHere } : undefined}
                calm={look ? look.calm : true}
                beat={prefs.depthBeat ? { live: beat3d.live, kind: prefs.depthBeatKind === 'bounce' ? 'bounce' : 'push', amount: prefs.depthBeatAmount ?? 1 } : undefined}
                motion={{ shape: motionChoice(prefs.depthShape), amount: depthMotion ? prefs.depthMotion ?? 1 : 0, speed: prefs.depthSpeed ?? 1 }}
                halted={(slideshow ? halted : !!props.hold) || !depthMotion}
                looks={looksHere} sharpen={prefs.sharpen && prefs.smoothFit} />
            )}
            {/* 3D photos (end) */}
            {up.src && item && (
              <div ref={upLayer} className={`upscaled-layer${up.hidden ? ' hide' : ''}`}>
                <ImageStage key={up.src} src={up.src} kind="image" name={`${item.name} (upscaled)`} fit={s.fit} zoom={zoom} rot={rot} prefs={prefs} paused
                  onInfo={up.onShown} onError={up.onFailed} />
              </div>
            )}
            {up.src && up.compare && <UpscaleCompare layer={upLayer} drawn={drawn} label={up.label} keys={!!props.keys} />}
            {drawn && shownFaces.length > 0 && lookMirror === 'off' && (
              <FaceLayer faces={shownFaces} rect={drawn} onShowPerson={props.onShowPerson} onOpenPerson={props.onOpenPerson} tools={faceTools}
                onChanged={() => setFaceReload((n) => n + 1)} onMessage={setFlash} onAsking={setFaceAsking} />
            )}
          </div>
          </div>
        )}
        {tx.above}
        {align.ghost}
        {swipeOn && edgeHover && (
          <div className={`edge-arrow ${edgeHover}${canGo(edgeHover) ? '' : ' end'}`} aria-hidden="true">
            <span><SideChevronIcon size={28} dir={edgeHover === 'prev' ? 'left' : 'right'} /></span>
          </div>
        )}
        {!item && <div className="media-failed">Nothing to play here.</div>}
        {drawing && <div className="zoom-rect drawing" style={{ left: drawing.x, top: drawing.y, width: drawing.w, height: drawing.h }} />}
        {rect && !drawing && (
          <div className="zoom-rect" style={{ left: rect.x, top: rect.y, width: rect.w, height: rect.h }}>
            <span>Click inside to zoom</span>
          </div>
        )}
      </div>
      {!mini && (zoomed || (isDoc && Math.abs(docZoom - 1) > 0.01)) && (
        <button type="button" className="zoom-badge" onClick={() => { setZoom(NO_ZOOM); setDocZoom(1); }}
          title={isDoc ? 'Reset zoom (0)' : 'How big it is drawn, in % of its own pixels (1 = 100 %) · click to fit it again (0)'}>
          {isDoc ? Math.round(docZoom * 100) : zoomPercent(zoom, realNow.current)}%{!isDoc && !prefs.smoothZoom ? ' · crisp' : ''} · Reset
        </button>
      )}
      {up.bar}
      {flash && (
        <div className={`p-flash${flash.made ? ' act' : ''}`} role="status">
          {flash.text}
          {flash.made && (
            <button type="button" className="btn btn-sm" onPointerDown={(e) => e.stopPropagation()} onClick={() => {
              const m = flash.made!;
              setFlash(null);
              void openMade(m.ids, m.from);
            }}>{flash.made.ids.length === 1 ? 'Open it' : 'Open the first'}</button>
          )}
        </div>
      )}
      {infoOpen && infoAllowed && item && (
        <InfoPanel item={item} natural={natural} playedSeconds={isVideo ? time.dur : 0} folder={props.folderOf?.(item)}
          reload={infoReload} onClose={toggleInfo} edit={inVault && props.onFavourite && props.onWeight && props.undoAll ? {
            onFavourite: () => toggleFavourite(), onWeight: changeWeight, onChanged: itemEdited, onTyping: setTyping,
            onStep: (d) => go(d > 0 ? 'next' : 'prev'), onUndo: () => void undoHere(), onRedo: () => void redoHere(),
          } : undefined} />
      )}
      {resumed != null && !mini && (
        <div className="resume-chip" role="status">
          Resumed at {formatTime(resumed * 1000)} ·{' '}
          <button type="button" className="link" onClick={() => { seekTo(0); setResumed(null); }}>Start over</button>
        </div>
      )}
      {menu && (
        <ContextMenu x={menu.x} y={menu.y} title={item?.name} onClose={() => setMenu(null)} items={[
          ...(canEdit ? [
            { label: 'Edit…', hint: 'E · crop, straighten, colour', onSelect: () => openEditor() },
            { label: 'Rotate right…', hint: 'R', onSelect: () => openEditor(1) },
            { label: 'Rotate left…', hint: 'Shift+R', onSelect: () => openEditor(3) },
          ] : [
            { label: 'Rotate right', hint: 'R', onSelect: () => { setMenu(null); rotate(1); } },
            { label: 'Rotate left', hint: 'Shift+R', onSelect: () => { setMenu(null); rotate(-1); } },
          ]),
          ...(rot && inVault ? [{ label: rotSaving ? 'Saving the rotation…' : 'Save rotation', hint: 'keeps it turned', onSelect: () => { setMenu(null); saveTurn(); } }] : []),
          ...(rot ? [{ label: 'Back the right way round', onSelect: () => { setMenu(null); rotate(-rot); } }] : []),
          ...(item?.kind === 'image' && inVault ? [{ label: savingSubject ? 'Saving the subject…' : 'Save subject as PNG', hint: 'cut out, next to the original', sepBefore: true, onSelect: () => { setMenu(null); void saveSubject(); } }] : []),
          ...(isVideo && inVault ? [{ label: 'Find the best frames…', hint: 'save as pictures', sepBefore: true, onSelect: () => { setMenu(null); forVideo(setBestFrames); } }] : []),
          ...(faceCapable ? [
            { label: 'Show faces', hint: 'for a moment', sepBefore: true, onSelect: () => { setMenu(null); flashFaces(); } },
            { label: `Scan for faces in this ${what}`, onSelect: () => { setMenu(null); scanFaces(); } },
            { label: "Show 'not important' faces too", checked: hiddenFaces, onSelect: () => { setMenu(null); toggleHiddenFaces(); } },
            { label: 'Show poor faces too', hint: 'small, blurry, turned', checked: poorFaces, onSelect: () => { setMenu(null); togglePoorFaces(); } },
            { label: 'Reset faces and scan again…', hint: 'mark them again', onSelect: () => { setMenu(null); askReset(); } },
            { label: 'Always show face boxes', checked: prefs.faceBoxes, sepBefore: true, onSelect: () => { setMenu(null); setFaceBoxes(!prefs.faceBoxes); } },
          ] : []),
          // The same actions as the library's right-click menu (tags, move, rename, share…).
          ...(inVault && item?.itemId != null ? [
            ...(props.onFavourite ? [{ label: fav ? 'Remove from favourites' : 'Add to favourites', hint: 'F', sepBefore: true, onSelect: () => { setMenu(null); toggleFavourite(); } }] : []),
            ...(ownTags ? [{ label: 'Tags…', hint: 'T', onSelect: () => { setMenu(null); setTagging({ ids: [item.itemId!], name: item.name }); } }] : []),
            ...libMenu.map((m, k) => (k === 0 ? { ...m, sepBefore: false } : m)),
            ...(!props.compact ? [{ label: 'Move to trash', hint: 'Delete', danger: true, sepBefore: true, onSelect: () => { setMenu(null); deleteCurrent(); } }] : []),
          ] : []),
        ]} />
      )}
      {tagging && (
        <TagWindow ids={tagging.ids} name={tagging.name} did={pushUndo} onChanged={itemEdited} onClose={() => setTagging(null)}
          onUndo={() => void undoHere()} onRedo={() => void redoHere()} />
      )}
      {resetAsk && (
        <ConfirmDialog title="Reset faces and scan again?" confirm="Reset and scan" danger
          onClose={() => setResetAsk(null)}
          onConfirm={() => {
            setResetAsk(null);
            void scanFaces(true, resetAsk.id, resetAsk.what);
          }}>
          Every face found in this {resetAsk.what} is forgotten — who they are, “not important”, “this isn't…” — and the {resetAsk.what} is
          scanned again, so you can mark them all again. Other pictures and the person folders don't change. Ctrl+Z puts them back.
        </ConfirmDialog>
      )}
      {miniControls}

      {!props.compact && !mini && (
        <div className="p-top">
          <div className="p-title">
            {props.title}
            {item && (
              <>
                <span className="p-name">{item.name}</span>
                <span className="faint">{index >= 0 ? `${index + 1} of ${total}` : `${orderLabel} · ${total} files`}</span>
                {props.subtitle?.(item)}
              </>
            )}
          </div>
          <div className="row">
            {item?.itemId != null && props.onWeight && (
              <Dropdown className="btn btn-sm glass" label={ComesUp(weight)} title="How often it comes up when the sort is “Random, some more often”"
                items={HOW_OFTEN.map((w) => ({ label: howOften(w), checked: w === weight, onSelect: () => changeWeight(w) }))} />
            )}
            {item?.itemId != null && props.onFavourite && (
              <button type="button" className={`btn btn-icon glass${fav ? ' accent' : ''}`} aria-label={fav ? 'Remove from favourites' : 'Add to favourites'}
                title={fav ? 'Remove from favourites (F)' : 'Add to favourites (F)'} aria-pressed={fav} onClick={() => toggleFavourite()}><HeartIcon filled={fav} size={18} /></button>
            )}
            {props.topRight}
            {infoAllowed && (
              <button type="button" className={`btn btn-icon btn-sm glass${infoOpen ? ' accent' : ''}`} aria-pressed={infoOpen} aria-label="Info (I)"
                title="Info: size, dates, folder, tags and note (I)" onClick={toggleInfo}><InfoIcon /></button>
            )}
            {props.keys && (
              <button type="button" className="btn btn-icon btn-sm glass" aria-label="Shortcuts" title="Keyboard and mouse shortcuts (?)" onClick={() => setHelp(true)}>
                <HelpIcon />
              </button>
            )}
          </div>
        </div>
      )}
      {s.beatDrop && <BeatHit n={hitN} stage={stageRef} />}

      {props.bare || mini ? null : props.compact ? (
        <>
          <div className="p-badges">
            {props.title}
            <span className="chip-dark mono">{item ? `${item.kind.toUpperCase()}${item.kind === 'video' && s.speed !== 1 ? ` ${s.speed}×` : ''}` : ''}</span>
          </div>
          <button type="button" className={`p-sound${muted ? '' : ' on'}`} aria-label={muted ? 'Muted — click to turn sound on' : 'Sound on — click to mute'}
            onClick={() => set({ muted: !sound.muted })}>{muted ? <MuteIcon /> : <SoundIcon />}</button>
          <div className="p-bottom">
            {timeline}
            <div className="row" style={{ gap: 6 }}>
              <button type="button" className="pbtn" aria-label="Previous" title="Previous" onClick={() => go('prev')}><PrevIcon size={14} /></button>
              <button type="button" className="pbtn main" aria-label={slideshow && !paused ? 'Pause' : 'Play'} onClick={() => {
                if (slideshow && !paused) setPaused(true);
                else { setSlideshow(true); setPaused(false); }
              }}>{slideshow && !paused ? <PauseIcon size={14} /> : <PlayIcon size={14} />}</button>
              <button type="button" className="pbtn" aria-label="Next" title="Next" onClick={() => go('next')}><NextIcon size={14} /></button>
              <Dropdown up className={`pbtn${s.order === 'shuffle' || s.order === 'random' || s.order === 'weighted' ? ' on' : ''}`}
                ariaLabel={`Sort: ${orderLabel}`} title={`Sort: ${orderLabel}`} label={<ShuffleIcon size={14} />} items={orderItems} />
              <button type="button" className={`pbtn${s.repeat !== 'off' ? ' on' : ''}`} aria-label={repeatName(s.repeat, item?.kind)} title={repeatName(s.repeat, item?.kind)}
                onClick={cycleRepeat}><RepeatIcon size={14} />{s.repeat === 'one' && <small>1</small>}</button>
              <Dropdown up className="pbtn mono" ariaLabel={`Playback speed: ${s.speed}×`} title="Speed (videos)" label={`${s.speed}×`} items={speedItems} />
              <input type="range" min={0} max={1} step={0.01} value={sound.volume} aria-label="Volume" className="vol"
                onChange={(e) => set({ volume: Number(e.target.value), muted: false })} />
              {props.panelExtra}
            </div>
          </div>
        </>
      ) : (
        <div className="p-controls">
          {timeline}
          <div className="row" style={{ gap: 8 }}>
            <button type="button" className="pbtn lg" aria-label="Previous" title={isVideo || isGif ? 'Previous (Shift+Space)' : 'Previous (←)'} onClick={() => go('prev')}><PrevIcon /></button>
            <button type="button" className={`btn btn-primary slideshow${ringOn ? ' ringed' : ''}`} aria-pressed={slideshow && !paused} onClick={toggleSlideshow}
              title={isVideo || isGif || isDoc ? 'Slideshow' : 'Slideshow (Space)'}>
              {ringOn ? (
                <SlideRing read={readRing} beats={beat.live}>{slideshow && !paused ? <PauseIcon size={12} /> : <PlayIcon size={12} />}</SlideRing>
              ) : slideshow && !paused ? <PauseIcon /> : <PlayIcon />} Slideshow
            </button>
            <button type="button" className="pbtn lg" aria-label="Next" title={isVideo || isGif ? 'Next (Ctrl+Space)' : 'Next (→)'} onClick={() => go('next')}><NextIcon /></button>
            {(isVideo || isGif) && !slideshow && (
              <button type="button" className="pbtn lg" aria-label={paused ? 'Play' : 'Pause'} title={paused ? 'Play (Space)' : 'Pause (Space)'} onClick={() => setPaused((p) => !p)}>
                {paused ? <PlayIcon /> : <PauseIcon />}
              </button>
            )}
            {timedTools}
            <span className="vsep" />
            {/* With the video tools showing, sort and repeat shrink to icons (names in the tooltip). */}
            <Dropdown up className={`btn btn-sm glass${s.order === 'shuffle' || s.order === 'random' || s.order === 'weighted' ? ' accent-soft' : ''}`}
              label={<><ShuffleIcon />{timedTools ? '' : ` ${orderLabel}`}</>} title={`Sort: ${orderLabel}`} ariaLabel={`Sort: ${orderLabel}`} items={orderItems} />
            <button type="button" className={`btn btn-sm glass${s.repeat !== 'off' ? ' accent-soft' : ''}`} onClick={cycleRepeat}
              title={`${repeatName(s.repeat, item?.kind)} (a click: off → all → this one)`}
              aria-label={repeatName(s.repeat, item?.kind)}>
              <RepeatIcon />{timedTools ? (s.repeat === 'one' ? ' 1' : '') : ` ${repeatName(s.repeat, item?.kind)}`}
            </button>
            {isVideo && speedButton}
            {beatBadge}
            <div className="row" style={{ marginLeft: 'auto', gap: 8 }}>
              {canEdit && (
                <button type="button" className="pbtn lg" aria-label="Edit (E)" title="Edit: crop, straighten, rotate, flip, light and colour — saved as a copy (E)"
                  onClick={() => openEditor()}><EditPictureIcon size={18} /></button>
              )}
              {canTurn && !canEdit && (
                <div className="rotate-ctl" role="group" aria-label="Rotate">
                  <button type="button" className="pbtn lg" aria-label="Rotate left" title="Rotate left (Shift+R)" onClick={() => rotate(-1)}><RotateIcon size={18} dir="left" /></button>
                  <button type="button" className="pbtn lg" aria-label="Rotate right" title="Rotate right (R)" onClick={() => rotate(1)}><RotateIcon size={18} /></button>
                  {rot !== 0 && inVault && (
                    <button type="button" className="btn btn-sm btn-primary rot-save" disabled={rotSaving} onClick={() => saveTurn()} title={saveTip}>
                      {rotSaving ? 'Saving…' : 'Save rotation'}
                    </button>
                  )}
                </div>
              )}
              {up.button}
              {(isPicture || isVideo3d) && !failed && !props.compact && (
                <div className="depth-btns" role="group" aria-label="3D">
                  <button type="button" className={`pbtn lg${depthAuto ? ' on' : ''}`} aria-pressed={depthAuto} aria-label={W.motion.name}
                    title={depthAuto ? `${W.motion.name} is on (shape, amount and speed in ${SETTINGS_3D}) · click to turn off` : `${W.motion.name}: ${W.motion.hint}`}
                    onClick={() => void toggleMotion()}>
                    <OrbitIcon size={18} />
                  </button>
                  <button type="button" className={`pbtn lg depth-btn${prefs.depthMouse ? ' on' : ''}`} aria-pressed={!!prefs.depthMouse}
                    aria-label={W.mouse.name} title={prefs.depthMouse ? `${W.mouse.name} is on (strength in ${SETTINGS_3D}) · click to turn off` : `${W.mouse.name}: ${W.mouse.hint}`}
                    onClick={toggleDepthMouse}>
                    3D
                  </button>
                  {/* Every 3D choice, in one menu. */}
                  <Dropdown up className={`pbtn lg wide${depthMenuOn ? ' on' : ''}`} label="3D ▾" title="Everything in 3D: motion, the subject, looks, GIFs and videos" items={depthMenu} />
                  {depthLift && inVault && item?.kind === 'image' && (
                    <button type="button" className="pbtn" aria-label="Save subject as PNG" disabled={savingSubject}
                      title="Save the subject cut out (a PNG with a transparent background) next to the original · Ctrl+Z undoes it"
                      onClick={() => void saveSubject()}>
                      <SubjectPngIcon size={16} />
                    </button>
                  )}
                </div>
              )}
              <ScalingMenu prefs={prefs} up className="pbtn lg wide" first={viewMenu} />
              <button type="button" className="pbtn lg" aria-label={muted ? `Unmute (${muteKey})` : `Mute (${muteKey})`}
                title={beatQuiet ? 'Slideshow videos stay muted while the slideshow follows the beat' : muted ? `Unmute (${muteKey})` : `Mute (${muteKey})`}
                onClick={() => set({ muted: !sound.muted })}>
                {muted ? <MuteIcon /> : <SoundIcon />}
              </button>
              <input type="range" min={0} max={1} step={0.01} value={sound.volume} aria-label="Volume" title={isVideo || isAudio ? 'Volume (↑ / ↓)' : 'Volume'} className="vol"
                onChange={(e) => set({ volume: Number(e.target.value), muted: false })} />
              {props.onMinimize && (
                <button type="button" className="pbtn lg" aria-label="Mini player (M)" title="Mini player: keep watching in a corner while you browse (M)" onClick={props.onMinimize}>
                  <MiniPlayerIcon />
                </button>
              )}
              {props.onFullscreen && (
                <button type="button" className="pbtn lg" aria-label="Clean full screen (F11)" title="Clean full screen (F11)" onClick={props.onFullscreen}>
                  <FullscreenIcon />
                </button>
              )}
            </div>
          </div>
        </div>
      )}
      {gifMaker && (
        <GifMakerDialog itemId={gifMaker.id} name={gifMaker.item.name} src={gifMaker.item.src} at={gifMaker.at} dur={gifMaker.dur} loop={gifMaker.loop}
          videoWidth={gifMaker.width} rot={gifMaker.rot} onClose={() => setGifMaker(null)}
          onSaved={(r, n) => saved(r, n, 'in this folder')} />
      )}
      {mp4Cut && (
        <Mp4CutDialog itemId={mp4Cut.id} name={mp4Cut.item.name} at={mp4Cut.at} dur={mp4Cut.dur} loop={mp4Cut.loop} turned={mp4Cut.rot !== 0} onClose={() => setMp4Cut(null)}
          onSaved={(r, n) => saved(r, n, 'in this folder')} />
      )}
      {editing && (
        <ImageEditor key={editing.item.key} item={editing.item} startQuarter={editing.quarter} onClose={() => setEditing(null)}
          onMessage={flashMade} onSaved={() => { lastTurn.current = peekUndo(); }}
          onSaveRotation={(q) => { void saveTurn(q, editing.item); }} />
      )}
      {bestFrames && (
        // Saved frames can be undone with Ctrl+Z right here, like a saved rotation.
        <BestFramesDialog item={bestFrames.item} rot={bestFrames.rot} onClose={() => setBestFrames(null)} onMessage={flashMade} onSaved={() => { lastTurn.current = peekUndo(); }} />
      )}
      {help && <ShortcutsDialog onClose={() => setHelp(false)} />}
      {depthSettings && <DepthSettingsDialog prefs={prefs} onClose={() => setDepthSettings(false)} />}
      {prepAsk && (
        <Prepare3DDialog what={`“${prepAsk.name}”`} initial={prepAsk.initial} items={prepAsk.items}
          onClose={() => setPrepAsk(null)} onStarted={setFlash} />
      )}
    </div>
  );
}

