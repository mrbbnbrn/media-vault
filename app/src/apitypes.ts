// The shapes of what the backend sends and takes (settings, items, folders,
// faces, jobs…), and the default settings. api.ts re-exports all of it, so
// `import { type Item } from './api'` keeps working.

import type { MotionChoice } from './depth';
import type { CoverPos } from './coverframe';

export interface LockSettings {
  idleMinutes: number;
  onSystemLock: boolean;
  onMinimize: boolean;
  safetyNetMinutes: number;
  /** The combination that locks from anywhere, like "Ctrl+Shift+L" (panickey.ts). */
  panicKey: string;
  /** What counts as input for both: any program on this PC (true), or only this window (also when missing). */
  idleWholePc?: boolean;
}

/** The panic key; `everywhere` false: another program has it, so it only works in this window. */
export interface PanicKeyState {
  key: string;
  everywhere: boolean;
}

export interface ViewerSettings {
  smoothFit: boolean;
  smoothZoom: boolean;
  sharpen: boolean;
  seekSeconds: number;
  seekBigSeconds: number;
  /** Last mute choice, used by every player. */
  muted: boolean;
  soundVolume: number;
  /** Items per row in the library grid (0 = automatic). */
  gridColumns: number;
  /** A soft, blurred colour glow of the picture behind it instead of black. */
  ambient: boolean;
  /** Boxes around found faces in the viewer (also switched from the library). */
  faceBoxes: boolean;
  /** The slideshow / timing settings last used in the viewer (restored next time; normalised when read). */
  lastPlayback?: Record<string, unknown> | null;
  /** Slideshow "Line up faces": the main face stays at the same place and size. */
  alignFaces?: boolean;
  /** The picture grows out of its tile when opened and shrinks back into it when closed. */
  openCloseAnim?: boolean;
  /** Slideshow: a small ring by the Slideshow button shows the time to the next item. */
  slideRing?: boolean;
  /** Face boxes in the viewer include the "not important" faces (dimmed). */
  hiddenFaces?: boolean;
  /** 3D photos: the picture follows the mouse (the viewer's 3D button). */
  depthMouse?: boolean;
  /** 3D photos: how strong the depth is (1 = as designed). */
  depthAmount?: number;
  /** 3D photos with the mouse: how strongly it reacts (1 = the picture's edge leans all the way). */
  depthReact?: number;
  /** 3D photos (the 3D menu → Movement → By itself): still pictures move gently in depth, in slideshows and while just open. */
  depthAuto?: boolean;
  /** …how far they move (1 = as designed; 0.3–4), how fast (1 = as designed; 0.25–4) and along which shape. */
  depthMotion?: number;
  depthSpeed?: number;
  depthShape?: MotionChoice;
  /** 3D photos: how much the depth map's edges are softened (0.25 sharp – 2 soft; absent = automatic: Best 0.5, Fast 1). */
  depthEdges?: number; // 0 = automatic
  /** 3D for moving pictures (GIFs, animated WebP/PNG; videos too): its own switch and amount (1 = as designed). */
  depthMoving?: boolean;
  depthMovingAmount?: number;
  /** 3D to the beat: with music playing, a push closer or a little bounce on each beat, this strong (1 = as designed). */
  depthBeat?: boolean;
  depthBeatKind?: 'push' | 'bounce';
  depthBeatAmount?: number;
  /**
   * Prepared 3D for videos and GIFs (video3d.ts): what the Prepare 3D window was last set to (each video
   * keeps its own choices with its 3D; the pictures' switches never apply to it). The long side of its pictures (512, 768 or 1024).
   */
  video3dSize?: number;
  /** Every frame (1) or every second frame (2). */
  video3dEvery?: number;
  /** A calmer 3D camera on videos and GIFs (slower, smaller, less on fast scenes). */
  video3dCalm?: boolean;
  /** The effects ticked: Lift-off (amount 0.3–3), 3D only on the subject, sharper depth edges (strength 0.2–1), Layered 3D. */
  video3dLift?: boolean;
  video3dLiftAmount?: number;
  video3dSubjectOnly?: boolean;
  video3dEdges?: boolean;
  video3dEdgesAmount?: number;
  video3dLayered?: boolean;
  /** Layered 3D's fill worked out on every frame (1), every 2nd (2) or every 3rd (3); the others reuse it. */
  video3dFillEvery?: number;
  /** Models for videos ('' = the same as for pictures): depth (may be a video model), outline, fill ('simple' = Simple). */
  video3dDepthModel?: string;
  video3dSubjectModel?: string;
  video3dFillModel?: string;
  /** The old slideshow setting "3D photos" has been carried over to depthAuto (done once). */
  depthAutoMigrated?: boolean;
  /** 3D photos: which depth model ('v2-small' Fast, 'da3-mono-large' Best; '' = the best one installed; the retired 'da3-base' falls back to the best installed). */
  depthModel?: string;
  /** 3D photos: 'high' sends bigger pictures to models that take any size (more detail, about twice as slow). */
  depthDetail?: 'standard' | 'high';
  /** Subject effects (pictures only): which subject outline model ('birefnet-lite' Fast, 'birefnet' Best; '' = the best one installed). */
  subjectModel?: string;
  /** Lift-off: the subject comes forward a little with a soft shadow behind it, this strong (1 = as designed; 0.3–3). */
  depthLift?: boolean;
  depthLiftAmount?: number;
  /** Sharper depth edges (pictures with an outline): the depth follows the subject's outline, this strong (0.2–1). */
  depthEdges3d?: boolean;
  /** Crisp edges: the depth model's own edges, put on the picture's own, and filled in behind (crisp.ts). */
  depthCrisp?: boolean;
  /** Sharper fill: the fill model gets cut-outs around what it fills instead of the whole picture. */
  depthFillSharp?: boolean;
  /** Auto strength: busy pictures move less, calm ones more (smart3d.ts). */
  depthAutoAmount?: boolean;
  /** Smart camera: each picture moves in a way that suits it, instead of the chosen shape. */
  depthSmart?: boolean;
  /** Real 3D (SHARP), an experiment: the picture as a scene of 3D blobs (splat.ts). */
  depthSharp?: boolean;
  depthEdgesStrength?: number;
  /** The 3D menu's switch: off for now, with everything kept as it is set. */
  depthOff?: boolean;
  /** The look last picked in the 3D menu (looks3d.ts: a built-in one's id, or the name of one of your own with "my:" before it; '' = none yet). */
  depthLook?: string;
  /** Your own looks: a name, and the 3D settings it stands for. */
  depthLooks?: { name: string; set: Partial<ViewerSettings> }[];
  /** 3D only on the subject: the background stays still, only the subject moves in 3D. */
  depthSubjectOnly?: boolean;
  /** Layered 3D: a filled-in background behind the subject; how it's filled ('' = Simple, 'migan' MI-GAN, 'lama' LaMa). */
  depthLayered?: boolean;
  inpaintModel?: '' | 'migan' | 'lama';
  /** Pictures' depth maps and outlines are worked out (and saved) while the app is left alone for a while. */
  depthIdlePrepare?: boolean;
  // ---- 3D looks for pictures (docs/picture-3d-looks-plan.md) ----
  /** Focus: parts far from the focus depth go softly out of focus. What stays sharp, the focus pull, its time (s), blur (0–1), sharp range (0–1), round lights, miniature. */
  depthFocus?: boolean;
  depthFocusOn?: 'subject' | 'mouse' | 'face';
  depthFocusPull?: 'off' | 'start' | 'swing';
  depthFocusPullSec?: number;
  depthFocusBlur?: number;
  depthFocusRange?: number;
  depthFocusRound?: boolean;
  depthFocusMini?: boolean;
  /** Border fill: a painted border (share of the short side, 0.04–0.15) spent on less zoom or bigger moves. */
  depthBorder?: boolean;
  depthBorderSize?: number;
  depthBorderUse?: 'zoom' | 'moves';
  /** Wiggle: the camera jumps between 2–4 viewpoints, 3–8 times a second, back and forth or round, sideways / up and down / diagonal, with a short glide; the saved GIF's width. */
  depthWiggle?: boolean;
  depthWiggleViews?: number;
  depthWiggleSpeed?: number;
  depthWiggleOrder?: 'bounce' | 'round';
  depthWiggleDir?: 'side' | 'updown' | 'diagonal';
  depthWiggleSmooth?: boolean;
  depthWiggleGifWidth?: number;
  /** Discovery river: the current's speed (1 = normal), how many items flow (1 = as designed) and how many depth layers. */
  riverFlow?: number;
  riverDensity?: number;
  riverLayers?: number;
  /** Discovery river: flows in from the left, or falls from the top. */
  riverDir?: 'left' | 'top';
  /** Face boxes in the viewer include the "poor faces" (too small, blurry or turned; dimmed). */
  poorFaces?: boolean;
  /** Discovery river: pictures, or round faces of known people (whose: riverPeople, empty = everyone; smallest face in px: riverFaceMin). */
  riverMode?: 'pictures' | 'faces';
  /** Discovery river: only pictures, only videos, or both. */
  riverKinds?: 'both' | 'pictures' | 'videos';
  riverPeople?: number[];
  riverFaceMin?: number;
  // ---- a person's faces (face wall, Best faces, face time-lapse) ----
  /** "Smallest face" of each (pixels tall in the original picture). */
  faceWallMin?: number;
  bestFacesMin?: number;
  timelapseMin?: number;
  /** Best faces: how many to show. */
  bestFacesCount?: number;
  /** Time-lapse: faces per second, morph instead of a cut, and the part of each face's time spent morphing. */
  timelapseFps?: number;
  timelapseMorph?: boolean;
  timelapseMorphShare?: number;
  /** Viewer: drag sideways beside the picture, or click at the far left / right, to go to the previous / next item. */
  swipeNav?: boolean;
}

export const DEFAULT_VIEWER: ViewerSettings = {
  smoothFit: true, smoothZoom: true, sharpen: false, seekSeconds: 5, seekBigSeconds: 30, muted: true, soundVolume: 0, gridColumns: 0,
  ambient: false, faceBoxes: false, alignFaces: false, openCloseAnim: true, slideRing: true, hiddenFaces: false,
  depthMouse: false, depthAmount: 1, depthReact: 1,
  depthAuto: false, depthMotion: 1, depthSpeed: 1, depthShape: 'random', depthEdges: 0, depthMoving: false, depthMovingAmount: 0.6, depthBeat: false, depthBeatKind: 'push', depthBeatAmount: 1, video3dSize: 768, video3dEvery: 1, video3dCalm: true, video3dLift: false, video3dLiftAmount: 1, video3dSubjectOnly: false, video3dEdges: false, video3dEdgesAmount: 0.7, video3dLayered: false, video3dFillEvery: 1, video3dDepthModel: '', video3dSubjectModel: '', video3dFillModel: '', depthAutoMigrated: false,
  depthModel: '', depthDetail: 'standard',
  subjectModel: '', depthLift: false, depthLiftAmount: 1,
  depthEdges3d: false, depthCrisp: false, depthFillSharp: false, depthAutoAmount: false, depthSmart: false, depthSharp: false, depthEdgesStrength: 0.7, depthOff: false, depthLook: '', depthLooks: [], depthSubjectOnly: false,
  depthLayered: false, inpaintModel: '', depthIdlePrepare: true,
  depthFocus: false, depthFocusOn: 'subject', depthFocusPull: 'off', depthFocusPullSec: 1.5, depthFocusBlur: 0.4, depthFocusRange: 0.3, depthFocusRound: false, depthFocusMini: false,
  depthBorder: false, depthBorderSize: 0.08, depthBorderUse: 'zoom',
  depthWiggle: false, depthWiggleViews: 3, depthWiggleSpeed: 5, depthWiggleOrder: 'bounce', depthWiggleDir: 'side', depthWiggleSmooth: false, depthWiggleGifWidth: 640,
  riverFlow: 1, riverDensity: 1, riverLayers: 5, riverDir: 'left',
  poorFaces: false,
  riverMode: 'pictures', riverKinds: 'both', riverPeople: [], riverFaceMin: 0,
  faceWallMin: 40, bestFacesMin: 80, timelapseMin: 120, bestFacesCount: 24, timelapseFps: 8, timelapseMorph: false, timelapseMorphShare: 0.5,
  swipeNav: true,
};

export interface AppConfig {
  accent: string;
  lock: LockSettings;
  fullscreenControlsOnMouse: boolean;
  /** Grid previews: everything on screen plays, only the hovered one, or none (always muted). */
  preview: 'all' | 'hover' | 'off';
  /** While previewing, the hovered video/GIF shows uncropped. */
  wholeOnHover: boolean;
  /** Tiles play their small clip; under the mouse the video itself ('auto') or the clip too ('tiny'). */
  previewQuality?: 'auto' | 'tiny';
  /** Grid shows every item at its true shape (no cropping). */
  gridShape: boolean;
  viewer: ViewerSettings;
  /** Use the web engine shipped next to the app (full package). */
  builtinEngine: boolean;
  /** The web engine keeps nothing on the disk, from the next start on. */
  enginePrivate?: boolean;
  /** Small things the window remembers (switches.ts; changed only there). */
  remembered?: Record<string, string>;
  /** Make small preview clips of videos and GIFs in the background. */
  makePreviews: boolean;
  /** `makePreviews` was switched on once for everybody (App.tsx). */
  previewsOnAgain?: boolean;
  /** Hide the app's windows from screenshots, screen recording and screen sharing. */
  blockCapture: boolean;
  look: LookSettings;
  /** Remove camera info, location and dates from files that leave the vault. */
  stripMetadata: boolean;
  /** Files added on this PC that the window can't show (MOV, HEIC…) get a viewable copy. On when missing. */
  viewableCopies?: boolean;
  /** A Windows notification when a long job finishes in the background. */
  notifyDone: boolean;
  vaults: { path: string }[];
  lastVault: string | null;
  /** Settings → Faces → Poor faces: when a face is too small, blurry or turned to be trusted. */
  poorFaces?: PoorFaceSettings;
  /** After deleting for good, the space deleted files leave in the packs is reclaimed in the background. */
  autoReclaim?: boolean;
  /** The automatic reclaim rewrites every pack holding anything deleted (off: only packs at least a quarter unused). */
  reclaimAll?: boolean;
  /** The vault is read through for damage while nobody is at the PC. On when missing. */
  selfCheck?: boolean;
  /** Today's pick after unlocking (off: it never pops up). */
  todaysPick?: boolean;
  /** The face scan is paused (remembered across restarts). */
  facesPaused?: boolean;
  /** New pictures are scanned for faces only while nobody is at the computer (what you ask for is scanned at once). */
  facesAway?: boolean;
}

// ---- poor faces (begin) ----
/** A face below these is a "poor face": never named on its own or learned from, unless you name it. */
export interface PoorFaceSettings {
  /** Shorter than this (pixels of the item itself) = too small. 0 = off. */
  minPx: number;
  /** Less sharp than this, on a 0–100 scale = too blurry. 0 = off. */
  blur: number;
  /** Turned further away than this (degrees) = too turned. 90 = off. */
  turn: number;
}

export const DEFAULT_POOR_FACES: PoorFaceSettings = { minPx: 40, blur: 25, turn: 60 };

/** A poor face on the People page, and why it is one. */
export interface PoorFace extends Suggestion {
  small: boolean;
  blurry: boolean;
  turned: boolean;
}
// ---- poor faces (end) ----

export const DEFAULT_LOOK: LookSettings = {
  sidebarRail: false, hoverInfo: true, faceCrop: false, uiScale: 1, style: 'default', tileGap: 10, tileRadius: 8, topBar: [], minimap: true,
  sidebarWidth: 260,
};

export interface LookSettings {
  sidebarRail: boolean;
  /** The folder panel's width when not compact (px, 180–560; dragged on its right edge, sidebarwidth.ts). */
  sidebarWidth?: number;
  hoverInfo: boolean;
  faceCrop: boolean;
  /** 0.5–2, 1 = normal. */
  uiScale: number;
  style: 'default' | 'oled' | 'graphite' | 'midnight';
  tileGap: number;
  tileRadius: number;
  /** Top-bar buttons in order; empty = default. */
  topBar: string[];
  /** The scroll preview strip beside the grid's scrollbar (long grids only). */
  minimap?: boolean;
  /** Stacked folder cards fan out to the sides on hover. */
  fanCards?: boolean;
}

export interface VaultEntry {
  path: string;
  name: string;
  status: 'ready' | 'missing' | 'notVault';
  sizeBytes: number | null;
  /** Opens without a password (clicking it opens it). */
  passwordless: boolean;
  /** False for a vault without encryption. */
  encrypted?: boolean;
  /** Its vault.json is lost. With status 'ready' a copy on this PC can put it back (unlocking does). */
  keyLost?: boolean;
  /** The second copy of a vault: opened only to be a vault of its own from then on. */
  secondCopy?: boolean;
}

/** Saving the open library doesn't work at the moment. */
export interface SaveTrouble {
  /** Milliseconds since 1970. */
  since: number;
  why: string;
  /** The vault's folder can't be reached. */
  gone: boolean;
  /** The library was upgraded and the one before it can't be kept: nothing is saved until that works or you go on without it. */
  ask?: boolean;
}

/** The last changes of a vault that couldn't be saved when it was locked or closed. */
export interface Unsaved {
  path: string;
  name: string;
  at: number;
  since: number;
  why: string;
}

/** Originals no item points to, and items whose original is gone (strays.rs). */
export interface Strays {
  count: number;
  bytes: number;
  missing: number;
  tell: boolean;
}

/** The last "Check for damage" (kept in the library). */
export interface LastCheck {
  at: number;
  items: number;
  damaged: number;
  /** It got to the end (not stopped by the drive). */
  whole: boolean;
}

export interface SessionInfo {
  /** This opening of the vault (counted since the app started): what is saved for it names it (api.ts vaultSession). */
  serial?: number;
  path: string;
  name: string;
  items: number;
  folders: number;
  needsNewPassword: boolean;
  /** False for a vault that opens without a password (it never locks by itself). */
  hasPassword: boolean;
  /** False for a vault without encryption (its files are ordinary files). */
  encrypted?: boolean;
  /** "plain" or "encrypted" while the vault is being changed to that. */
  converting?: 'plain' | 'encrypted' | null;
  restoredFromBackup: string | null;
  /** Only right after unlocking. */
  login?: LoginInfo | null;
}

export interface LoginInfo {
  /** The previous opening (seconds, computer name). */
  last: { at: number; computer: string } | null;
  /** Wrong passwords / recovery words tried since then (seconds). */
  failed: number[];
}

export interface DamageReport {
  itemsChecked: number;
  bytesChecked: number;
  damaged: { id: number; name: string; location: string; inTrash: boolean; problem: string }[];
  thumbsRedone: number;
  /** Preview clips and prepared 3D files that will be made again. */
  madeRedone: number;
  /** vault.json, its copy or the library file was damaged and has been written again. */
  vaultFilesFixed: number;
  /** The drive stopped answering: the check ended there. */
  drive: string | null;
  backupsOk: number;
  backupsBad: string[];
  cancelled: boolean;
  seconds: number;
  /** Found by the vault itself while nobody was at the PC (then only `damaged` and `repaired` count). */
  byItself?: boolean;
  /** Damaged items that are good again, from the second copy. */
  repaired?: number;
}

/** How far a check for damage got that didn't get to the end. */
export interface CheckLeft {
  at: number;
  done: number;
  total: number;
}

/** Originals that can't be read, so removing (or adding) the encryption can't be finished with them. */
export interface EncryptionLeft {
  objects: string[];
  items: DamageReport['damaged'];
}

export interface ExportRequest {
  ids?: number[];
  folder?: number | null;
  all?: boolean;
  dest: string;
}

export interface ExportProgress {
  done: number;
  total: number;
  bytes: number;
  totalBytes: number;
  name: string;
}

export interface ExportDone {
  exported: number;
  bytes: number;
  failed: [string, string][];
  folder: string;
  /** Files whose camera info couldn't be removed although the setting asks for it, by kind ("HEIC"). */
  infoKept?: Record<string, number>;
  cancelled: boolean;
  error: string | null;
}

// ---- share as encrypted .7z ----

export interface ShareRequest {
  ids: number[];
  folders: number[];
  /** Full path of the .7z to create (".7z" is added if missing). */
  dest: string;
  password: string;
  encryptNames: boolean;
  /** 0 = store (no compression), 1–9 = LZMA2 level. */
  level: number;
  /** Split into parts of this many bytes (name.7z.001, .002, …); null = one file. */
  splitBytes: number | null;
  keepStructure: boolean;
}

/** Same shape as ExportProgress. */
export type ShareProgress = ExportProgress;

export interface ShareDone {
  files: number;
  bytes: number;
  archiveBytes: number;
  parts: string[];
  failed: [string, string][];
  infoKept?: Record<string, number>;
  cancelled: boolean;
  error: string | null;
}

// ---- end share ----

export interface EngineInfo {
  mode: 'builtin' | 'system' | 'fallback';
  available: boolean;
  version: string | null;
  /** The app's own build number ("dev" when it isn't a release). */
  build?: string;
}

/** A downloaded zip that was looked into (update.rs). */
export interface UpdateInfo {
  file: string;
  /** "Media Vault", "Face recognition"…: what it brings. */
  what: string[];
  /** It holds a version of the app (else only parts beside it). */
  app: boolean;
  /** Its build number and this version's; null = not known. */
  build: number | null;
  current: number | null;
  step: 'newer' | 'same' | 'older' | 'unknown' | 'parts';
  /** It may not open vaults this version has opened. */
  oldLibrary: boolean;
  bytes: number;
}

export interface UpdateStatus {
  build: number | null;
  /** "MediaVault (previous).exe", when it is there. */
  previous: { build: number | null; oldLibrary: boolean } | null;
  /** That file is the one running now (the newer one didn't open?). */
  runsPrevious: boolean;
}

export interface ScanRequest {
  ids?: number[];
  folder?: number | null;
  all?: boolean;
  again?: boolean;
}

export interface ScanStatus {
  queued: number;
  scanned: number;
  faces: number;
  failed: number;
}

export interface FaceIn {
  frameMs: number;
  x: number;
  y: number;
  w: number;
  h: number;
  score: number;
  descriptor: number[];
  /** Poor faces: height (px), sharpness and turn (degrees), measured when found. */
  px?: number;
  sharp?: number;
  turn?: number;
}

export interface FaceBox {
  id: number;
  frameMs: number;
  x: number;
  y: number;
  w: number;
  h: number;
  person: number | null;
  /** Named automatically (not by you). */
  auto?: boolean;
  /** Marked "not important" (only listed when asked for). */
  hidden?: boolean;
  /** Too small, blurry or turned to be trusted: shown only with "Show poor faces too". */
  poor?: boolean;
}

/** One face of a person, for the face wall, Best faces and the time-lapse (facecrops.rs). */
export interface PersonFace {
  id: number;
  mediaId: number;
  frameMs: number;
  x: number;
  y: number;
  w: number;
  h: number;
  /** The photo's best known date (seconds). */
  date: number;
  /** The picture's own size (0 when not known yet). */
  width: number;
  height: number;
  /** How tall the face is in the original picture (px). */
  facePx: number;
}

/** What was measured on a face (sharpness, looking at the camera, the five points). */
export interface FaceMeasure {
  id: number;
  sharp: number;
  /** 0 turned away … 1 straight at the camera; null without the faces pack. */
  front: number | null;
  /** Eyes, nose tip, mouth corners, as parts of the picture. */
  points: [number, number][] | null;
  facePx: number;
  /** All together, 0…1. */
  score: number;
  failed: boolean;
}

export interface Suggestion {
  faceId: number;
  item: Item;
  frameMs: number;
  x: number;
  y: number;
  w: number;
  h: number;
  confidence: number;
  /** Very likely: ticked by default. */
  sure: boolean;
}

export interface PersonGroup {
  person: {
    folder: number; name: string;
    /** Faces you confirmed. */
    known: number;
    unsure: number;
    /** Faces named automatically. */
    recognised?: number;
    /** Photos and videos showing them (their folder, or recognised anywhere). */
    photos?: number;
  };
  /** Unsure faces to tick, most alike first. */
  suggestions: Suggestion[];
  suggestionsTotal?: number;
  /** Named automatically, newest first. */
  recent?: Suggestion[];
  recentTotal?: number;
  /** "This looks like X in 46 photos" (few confirmed faces yet). */
  owner?: { photos: number; samples: Suggestion[] } | null;
}

export interface UnknownGroup {
  /** Stable while the group stays the same. */
  key?: number;
  faceIds: number[];
  samples: Suggestion[];
  photos: number;
  looksLike?: { folder: number; name: string; confidence: number } | null;
}

export interface MergeHint {
  a: number;
  aName: string;
  b: number;
  bName: string;
  confidence: number;
}

/** Native face recognition (InsightFace buffalo_l, the optional faces pack). */
export interface FaceEngineInfo {
  available: boolean;
  problem: string | null;
  folder: string | null;
  device: 'gpu' | 'cpu' | null;
  deviceKnown: boolean;
  /** ONNX Runtime comes from the upscaler pack. */
  sharedRuntime: boolean;
  /** Why the graphics card isn't used (it refused; it is tried again later). */
  cardProblem?: string | null;
}

/** "Test" in Settings: a picture with three faces on each device (faceid.rs `check`). */
export interface FaceEngineCheck {
  cpuMs: number;
  /** null: no graphics card that can be tried. */
  gpuMs: number | null;
  /** The card couldn't load the models (the processor does it then)… */
  gpuLoadError: string | null;
  /** …or loaded them and refused a picture. */
  gpuRunError: string | null;
}

export interface FaceEngineStatus {
  native: FaceEngineInfo;
  /** 'none': no faces pack, nothing is scanned. */
  active: 'buffalo_l' | 'none';
  /** Items still to be scanned again with the new model. */
  upgradeLeft: number;
  upgraded: number;
}

export interface FaceReview {
  people: PersonGroup[];
  unknown: UnknownGroup[];
  unknownTotal?: number;
  /** "Not important" people. */
  hidden?: UnknownGroup[];
  /** Faces too small, blurry or turned to be trusted, newest first. */
  poor?: PoorFace[];
  poorTotal?: number;
  /** "These look like the same person — merge?" */
  merges?: MergeHint[];
  status: ScanStatus;
  engine?: FaceEngineStatus;
}

/** How much the People page shows (more as you scroll). */
export interface ReviewRequest {
  /** Per person: how many suggestions. */
  more?: [number, number][];
  /** Per person: how many recognised faces. */
  recent?: [number, number][];
  groups?: number;
  /** How many poor faces. */
  poor?: number;
}

export interface OwnerProposal {
  person: number;
  name: string;
  /** One face per photo, most alike first. */
  faces: Suggestion[];
}

export interface SortOffers {
  /** Of the items asked about, still waiting to be scanned. */
  waiting: number;
  /** Of the items asked about (pictures, GIFs, videos), never scanned for faces. */
  unscanned?: number;
  /** Of the items asked about, the ones that couldn't be read. */
  failed?: number;
  /** How many people you confirmed faces of (0: there is nobody to sort by yet). */
  people?: number;
  /** `elsewhere`: items of it that are in another person's folder, with that person's name (they are copied, not moved). */
  offers: { folder: number; name: string; items: Item[]; elsewhere?: [number, string][] }[];
}

/** `unsure`: faces of a group less like the rest: named for now, the app doesn't learn from them and checks them again. */
export interface FacesAccepted {
  named?: number;
  unsure?: number;
  moved: number;
  tagged: number;
}

/** An item's faces before "Reset faces", for undo (faces.rs `FacesBefore`; only handed back). */
export interface FacesBefore {
  media: number;
}

/** What "Keep in every folder, store once" did (once.rs). */
export interface StoredOnce {
  /** Items that share another one's file now. */
  items: number;
  bytes: number;
  /** Files left alone: unreadable, or not the same after all. */
  left: number;
  stopped: boolean;
}

/** Why the face scan waits or goes slowly now (facescan.rs). */
export type FaceScanHold = 'paused' | 'pausedAll' | 'away' | 'card' | 'video' | 'showing' | 'hands';

/** The whole face scan: the app's own pass and the window's part together (facescan.rs `State`). */
export interface FaceScan {
  /** Everything waiting to be scanned. */
  waiting: number;
  /** What you asked for: how many items, and how many of them still wait. */
  asked: number;
  askedLeft: number;
  /** The folders you asked for, and whether single items were among it. */
  folders: number[];
  singleItems: boolean;
  /** Since this scan began. */
  done: number;
  faces: number;
  failed: number;
  secondsLeft: number | null;
  hold: FaceScanHold | null;
  device: string | null;
  /** The faces pack is missing or its models can't start. */
  problem: string | null;
}

/** "faces-scan-done": a scan, or the part you asked for, is done. */
export interface FaceScanDone {
  asked: boolean;
  folders: number[];
  singleItems: boolean;
  items: number;
  faces: number;
  failed: number;
  seconds: number;
  device: string | null;
  /** Other items that still wait. */
  waiting: number;
}

/** What was said about a face, to put it back (undo). */
export interface FaceWas {
  id: number;
  person: number | null;
  auto: boolean;
  namedAt: number | null;
  hidden: boolean;
  rejects: number[];
}

/** Everything joining two people changed (undo sends it back as it came). */
export interface PeopleMerge {
  keep: number;
  other: number;
  faces: number[];
  rejects: number[];
  rejectsNew: number[];
  notSameGone: [number, number][];
  notSameNew: [number, number][];
  madePerson: boolean;
}

/** The native analysis pass (analyse.rs). */
export interface AnalyseStatus {
  running: boolean;
  busy: boolean;
  /** Items done since it started, and per step. */
  done: number;
  thumbs: number;
  prints: number;
  faces: number;
  /** Items still with something to do. */
  left: number;
  facesLeft: number;
  /** The face scan as a whole. */
  scan?: FaceScan;
}

export interface AnalyseReport {
  id: number;
  thumb: boolean;
  print: string | null;
  faces: number | null;
  leftToWindow: boolean;
  ms: number;
}

export interface AppState {
  config: AppConfig;
  vaults: VaultEntry[];
  session: SessionInfo | null;
  minPasswordChars: number;
  saveTrouble?: SaveTrouble | null;
  unsaved?: Unsaved | null;
}

/** `audio`: music, played in the app. `file`: any other file, only stored and exported. */
export type Kind = 'image' | 'gif' | 'video' | 'text' | 'pdf' | 'audio' | 'file';

export interface Item {
  id: number;
  kind: Kind;
  name: string;
  ext: string;
  size: number;
  width: number | null;
  height: number | null;
  durationMs: number | null;
  favourite: boolean;
  weight: number;
  thumb: 'ok' | 'pending' | 'failed';
  /** The thumbnail's version (start of its stored id; changes when it is remade): part of its address. */
  thumbV?: string | null;
  importedAt: number;
  folderId: number | null;
  /** Best known date taken (seconds). */
  takenAt: number;
  views: number;
  /** When it was last looked at (seconds), if ever. */
  lastViewedAt?: number | null;
  /** In the trash since (ms). */
  deletedAt: number | null;
  /** Videos: a small preview clip (frame strip) exists. */
  preview: boolean;
  /** Videos: a tiny preview video (a few seconds, small, silent) exists. */
  tiny?: boolean;
  /** A free copy: the original's id. */
  copyOf: number | null;
  /** Other items share this item's stored file (original or free copies). */
  linked: boolean;
  note: string | null;
  /** Videos: where you left off (ms). */
  resumeMs: number | null;
  /** A tiny colour sketch of the thumbnail, drawn until it loads (sketch.ts); none yet = null or missing. */
  sketch?: string | null;
}

export interface Crumb {
  id: number;
  name: string;
}

export interface FolderCard {
  /** The newest / oldest picture date inside, subfolders included (seconds; 0 = empty). */
  newest?: number;
  oldest?: number;
  id: number;
  name: string;
  parentId: number | null;
  path: Crumb[];
  depth: number;
  items: number;
  directItems: number;
  subfolders: number;
  cover: number | null;
  coverKind: Kind | null;
  tags: string[];
  pinned: boolean;
  color: string | null;
  emoji: string | null;
  /** A person folder (face recognition learns this person from it). */
  person: boolean;
  /** Up to three pictures from inside (stacked cards). */
  samples: number[];
  note: string | null;
  /** When the folder was made (seconds). */
  createdAt: number;
  /** Size of everything inside, subfolders included (bytes). */
  bytes: number;
  /** Person folders: the face in the cover picture [x, y, w, h] (parts of its size), for the round cover. */
  coverFace?: [number, number, number, number] | null;
  /** The hand-set framing of the cover ("Adjust cover…", coverframe.ts); null = automatic. */
  coverPos?: CoverPos | null;
  /** Left out of the river, Today's pick, Memories and Random journey (leftout.rs): the folder that was chosen for, this one or one around it. */
  leftOut?: number | null;
}

/** A folder's banner: one item shown wide at the top of the folder (banner.rs). */
export interface FolderBanner {
  folder: number;
  media: number;
  kind: Kind;
  /** Where to look, top to bottom (0..1). */
  y: number;
  width: number | null;
  height: number | null;
}

export interface FolderView {
  folder: FolderCard | null;
  subfolders: FolderCard[];
  items: Item[];
}

export interface ItemFilter {
  /** number = that folder, null = top level, undefined = no folder limit */
  folder?: number | null;
  recursive?: boolean;
  folders?: number[];
  tags?: string[];
  favouritesOnly?: boolean;
  kinds?: Kind[];
  recentDays?: number;
  /** File name contains each of these. */
  names?: string[];
  trash?: boolean;
  /** Person folders: in the folder or confirmed by face recognition. */
  people?: number[];
  /** Only among these. */
  ids?: number[];
  /** What was looked at, last first (the last 5,000). */
  viewed?: boolean;
  /** For things that come up by themselves (the river, Memories): without the folders left out of that. */
  surprise?: boolean;
  /** The Filter button's choices. */
  narrow?: Narrow;
}

/** From (that one too), up to (that one not any more); null: no limit on that side. */
export type Span = [number | null, number | null];

/** The Filter button's choices (narrow.rs, filter.ts). */
export interface Narrow {
  /** Any of these. */
  kinds?: Kind[];
  /** Only favourites, or only the others. */
  favourite?: boolean;
  /** No tag of its own and none from its folders. */
  untagged?: boolean;
  /** Opened before, or never. */
  opened?: boolean;
  /** The item's date (seconds). */
  taken?: Span;
  shape?: 'upright' | 'sideways' | 'square';
  /** How long it plays (ms). */
  length?: Span;
  /** Bytes. */
  size?: Span;
  /** 0, under 1, 1, over 1. */
  weight?: 'never' | 'less' | 'usual' | 'more';
  noted?: boolean;
}

/** What "Clear this list" took away from an item (extras.rs), to put it back. */
export interface Viewed { id: number; at: number | null; views: number; resumeMs: number | null }

export interface Extracted {
  parent: number | null;
  items: number[];
  folders: number[];
  renamed: [number, string, string][];
}

export interface TrashFolder {
  id: number;
  name: string;
  location: string;
  deletedAt: number;
  items: number;
  bytes: number;
  cover: number | null;
}

/** What deleting folders would keep with "Keep them" (an item can be several; `total` counts it once). */
export interface FoldersProtected {
  favourites: number;
  copies: number;
  /** Originals with a free copy somewhere. */
  originals: number;
  total: number;
}

/** What "Keep them" did: its stamp (for undo), items and subfolders that went to the trash, items kept. */
export interface KeptTrash {
  stamp: number;
  items: number;
  folders: number;
  kept: number;
  /** The folders that went to the trash. */
  gone: number[];
}

export interface TrashView {
  folders: TrashFolder[];
  items: Item[];
  totalItems: number;
  totalBytes: number;
}

export interface Stats {
  items: number;
  bytes: number;
  folders: number;
  tags: number;
  favourites: number;
  neverViewed: number;
  totalViews: number;
  trashItems: number;
  trashBytes: number;
  byKind: { kind: Kind; items: number; bytes: number }[];
  byFolder: { id: number | null; name: string; items: number; bytes: number }[];
  byMonth: { month: string; items: number; bytes: number }[];
  mostViewed: Item[];
}

export interface Bookmark {
  id: number;
  positionMs: number;
  note: string;
}

/** The tags of several items at once (the tag window). */
export interface TagsOn {
  /** How many of the items there are. */
  total: number;
  /** Their own tags, by name; `items`: on how many of them. */
  own: { name: string; color: string | null; items: number }[];
  /** Tags that come from a folder above: [tag, the folder's name, on how many of them]. */
  inherited: [string, string, number][];
}

export interface TagCount {
  name: string;
  items: number;
  folders: number;
}

export interface Named<S = unknown> {
  id: number | null;
  name: string;
  settings: S;
}

export interface ArchiveInfo {
  path: string;
  name: string;
  parts: number;
  needsPassword: boolean;
  /** A .zip: without its password it is added as it is. */
  zip?: boolean;
  media: number;
  error: string | null;
}

export interface DropSummary {
  files: number;
  folders: number;
  archives: ArchiveInfo[];
  unsupported: number;
  /** What can't be imported, and why. */
  problems?: [string, string][];
}

export interface ImportProgress {
  job: number;
  done: number;
  total: number;
  bytes: number;
  current: string;
  source: string;
}

/** What bringing items back from the trash did. */
export interface Restored {
  /** How many of them are in the library now (the others were deleted for good). */
  there: number;
  /** How many of those are outside the folders now, because their folder is gone. */
  homeless: number;
}

export interface ImportReport {
  job: number;
  imported: number;
  duplicates: number;
  /** Which files were there already (the first 50). */
  duplicateNames?: string[];
  skipped: string[];
  skippedCount: number;
  failed: [string, string][];
  cancelled: boolean;
  bytes: number;
  seconds: number;
  /** The new items, in the order they were added. */
  ids?: number[];
  /** How many folders they are in (not in a folder counts as one), and which it is when it is only one (null: not in a folder). */
  folders?: number;
  folder?: number | null;
  /** Added, but not as one might expect: (name, what happened instead). */
  notes?: [string, string][];
  /** New items whose very same file was in another folder before: (the new one, the one there), and their size together. */
  elsewhere?: [number, number][];
  elsewhereBytes?: number;
  /** The folders it made, each after the one it is in. */
  newFolders?: number[];
}

/** An import that a lock or a closed app cut short (unfinished.rs). */
export interface UnfinishedImport {
  id: number;
  paths: string[];
  target: number | null;
  archiveFolder: boolean;
  keepArchives: boolean;
  /** It was given an archive password. */
  password: boolean;
  /** When it began (seconds). */
  since: number;
  done: number;
  total: number;
}

/** What "Make a viewable copy" did with the chosen items (viewable.rs). */
export interface ViewableAsked {
  /** Copies of these are being made now ("viewable-progress", then "viewable-done"). */
  copying: number;
  /** Plain files before, ordinary pictures or videos now. */
  shown: number;
  already: number;
  noTool: boolean;
}

/** "viewable-progress" */
export interface ViewableProgress {
  done: number;
  total: number;
  /** Everything together, 0…1. */
  fraction: number;
  made: number;
}

/** "viewable-done" */
export interface ViewableDone {
  made: number;
  failed: [string, string][];
  cancelled: boolean;
  error: string | null;
}

/** "copy_into": what was made, and why it stopped when it isn't all of it. */
export interface Copied {
  items: number[];
  folders: number[];
  error: string | null;
  /** Stopped with the Stop button. */
  cancelled: boolean;
}

/** "copy-progress" */
export interface CopyProgress {
  done: number;
  total: number;
  bytes: number;
  totalBytes: number;
}

export interface LocalItem {
  key: string;
  name: string;
  path: string;
  kind: Kind;
  size: number;
  modified: number;
}

export interface LocalSet {
  title: string;
  items: LocalItem[];
  start: number;
}

export interface StorageInfo {
  files: number;
  totalBytes: number;
  packFiles: number;
  reclaimableBytes: number;
  looseObjects: number;
}

export interface CacheInfo {
  thumbs: number;
  thumbBytes: number;
  previews: number;
  previewBytes: number;
  /** Thumbnail pages (a folder's thumbnails in a few objects; made again by themselves). */
  pages?: number;
  pageBytes?: number;
}

export interface DataInfo {
  faces: number;
  faceBytes: number;
  /** What smart search (no longer in the app) left in the library: items and bytes. */
  clipItems: number;
  clipBytes: number;
  backups: number;
  backupBytes: number;
  /** Of those, the copy made right before an upgrade, the way back to an older build: when (ms), and its size. */
  wayBackAt?: number | null;
  wayBackBytes?: number;
  libraryBytes: number;
  /** Why the last library backup couldn't be made (null: it was). */
  backupTrouble?: string | null;
}

/** One of the library backups (meta-backups/ in the vault folder). */
export interface LibraryBackup {
  name: string;
  /** When it was made (ms since 1970). */
  atMs: number;
  bytes: number;
  /** Made right before the library was upgraded. */
  beforeUpgrade?: boolean;
}

/** When the second copy is brought up to date by itself ('off': only with the button). */
export type SecondWhen = 'off' | 'unlock' | 'day' | 'week';

/** The second copy of the vault (second.rs). */
export interface SecondCopy {
  path: string;
  /** Its drive is connected. */
  here: boolean;
  when: SecondWhen;
  /** Remind after so many days without an update (0: never). */
  remindDays: number;
  /** The last whole update (ms since 1970). None: the first copy isn't finished. */
  updatedAt: number | null;
  items: number;
  bytes: number;
  checkedAt: number | null;
  /** What the last check said, and whether all was well. */
  check: string;
  checkOk: boolean;
  /** A check stopped part way: the next one goes on from there. */
  checkBegun?: boolean;
  /** The password or the recovery words changed since the last update: the old ones open the copy. */
  oldPassword: boolean;
  /** Originals damaged in the vault that are good in the copy. */
  repairable: number;
  lost: number;
  /** A question to answer before the next update. */
  ask: SecondQuestion | null;
  /** No room for an update beside the old copy: it can be started over. */
  full: boolean;
  /** Why the last update by itself didn't work. */
  trouble: string | null;
}

export interface SecondQuestion {
  /** Goes back with the answer. */
  id: string;
  text: string;
  yes: string;
  /** When the copy was made, and the vault saved last (ms since 1970). */
  copyAt: number | null;
  vaultAt: number | null;
  /** How many originals each has (null: nobody knows). */
  copyItems: number | null;
  vaultItems: number;
  /** Originals only one of them has. */
  onlyCopy: number;
  onlyVault: number;
  /** You said to leave the copy as it is. */
  left: boolean;
}

/** Items whose file isn't in the vault any more, and the second copy. */
export interface SecondMissing {
  set: boolean;
  here: boolean;
  /** The items it has the file of. */
  items: number[];
}

export interface SecondRunning {
  what: 'update' | 'check' | 'repair';
  /** Counts up with every job. */
  run?: number;
  byHand: boolean;
  /** Bytes (for a repair: files). */
  done: number;
  total: number;
}

export interface SecondStatus {
  /** Why this vault can't have a second copy. */
  notPossible: string | null;
  copy: SecondCopy | null;
  running: SecondRunning | null;
}

/** What a second copy in a chosen folder would be like. */
export interface SecondOffer {
  path: string;
  /** It is there already: only what is new gets copied. */
  again: boolean;
  bytes: number;
  free: number | null;
  seconds: number | null;
  refused: string | null;
}

/** A job of the second copy ended, or there is something to say about it. */
export interface SecondDone {
  text: string | null;
  error: boolean;
  button: 'update' | 'repair' | 'open' | null;
  /** Items that are good in the vault again. */
  repaired: number[];
}

export type StorageTask = 'convert' | 'reclaim' | 'deleteThumbs' | 'deletePreviews' | 'recover' | 'missingToTrash';

export interface StorageProgress {
  task: StorageTask;
  done: number;
  total: number;
}

export interface StorageDone {
  task: StorageTask;
  ok: boolean;
  message: string;
}

export type LockReason = 'idle' | 'safetyNet' | 'systemLocked' | 'sleep' | 'minimized' | 'panicKey' | 'manual';

// ---- Wi-Fi transfer with the phone (transfer/ in the backend) ----------------------------

/** A paired phone. */
export interface TransferPeer {
  id: string;
  name: string;
  /** When it was paired (seconds since 1970). */
  pairedAt: number;
  connected: boolean;
}

/** Pairing a phone: the steps after "Pair a phone". */
export interface TransferPairing {
  state: 'waiting' | 'code' | 'confirmed' | 'done' | 'failed';
  /** "004217" once known. */
  code: string | null;
  phoneName: string | null;
  /** End of the 2-minute window (ms since 1970). */
  expiresAt: number;
  /** Why it failed, or "Paired with …". */
  message: string | null;
}

export interface TransferStatus {
  listening: boolean;
  port: number | null;
  /** False: another program has the port the phone looks for this PC on (tried again by itself). */
  findable?: boolean;
  peers: TransferPeer[];
  /** Name of the connected phone. */
  connected: string | null;
  pairing: TransferPairing | null;
  /** A transfer is running in either direction. */
  busy: boolean;
  /** Items that go by themselves when the phone connects (0: none wait). */
  waiting?: number;
}

/** Payload of 'transfer-progress' (a few times a second while sending or receiving). */
export interface TransferProgress {
  dir: 'send' | 'receive';
  done: number;
  total: number;
  bytes: number;
  totalBytes: number;
  /** File name. */
  current: string;
}

/** Payload of 'transfer-done' (once per finished batch). */
export interface TransferDone {
  dir: 'send' | 'receive';
  /** Items sent / received. */
  done: number;
  /** Skipped: the other side already had them. */
  have: number;
  /** Skipped: the other side can't take that kind. */
  cant: number;
  /** (name, why) */
  failed: [string, string][];
  /** Why it was cut short, if it was. */
  stopped: string | null;
  /** …because someone pressed Stop, here or on the phone. */
  cancelled?: boolean;
  /** Sending broke off: this many go by themselves when the phone is back. */
  waiting?: number;
  /** The vault locked meanwhile. */
  locked?: boolean;
  /** Where the received items are: their folder when it is one, else "Received from phone". */
  folder: number | null;
  /** The folder "Received from phone". */
  landing?: number | null;
  /** The received items. */
  ids?: number[];
}

/** Payload of 'transfer-copies' (viewable copies of received HEIC, MOV… files are being made). */
export interface TransferCopies {
  done: number;
  total: number;
}

/** Payload of 'transfer-copies-done'. */
export interface TransferCopiesDone {
  made: number;
  /** (name, why) */
  failed: [string, string][];
  stopped: boolean;
}

/** What became of "Send to phone". */
export interface TransferQueued {
  items: number;
  /** Left out: the phone's vault takes only pictures, GIFs and videos. */
  skipped?: number;
  /** Left out: a file and its viewable copy go only once. */
  doubles?: number;
  /** The phone isn't here: they go when it connects. */
  waiting?: boolean;
}
