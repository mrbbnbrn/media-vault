// The library: folder tree, folder cards with covers, the media grid, search
// by tag and file name, the timeline, the trash, statistics, selection
// actions with undo, and importing by drag and drop.

import { canMakeViewable, isPhoneOriginal, viewableText } from '../phoneoriginal';
import { IMPORT_FILTERS, onlyShown, opensAsInfo, storedOnly, viewerList } from '../kinds';
import { FileInfoDialog } from '../components/StoredItems';
import { minimapLabel, PREVIEWS, viewTitle, NO_SEARCH, foldName, searchTitle, groupBy, saveColsLater, findAnchor } from './library/helpers';
import { FolderCards } from './library/FolderCards';
import { PinnedFolders, RailFolders, TreeFolders } from './library/FolderTree';
import { useFolderActs, type FolderPlace } from './library/folderacts';
import { ArchivePasswordDialog, ImportSummary, CoverPicker } from './library/LibraryDialogs';
import { SearchBar, type SearchValue, type SeekIn } from './library/SearchBars';
import { FilterButton, FilterChips } from './library/FilterButton';
import { ViewedLine } from './library/ViewedLine';
import { count, errText } from '../text';
import { MESSAGE_SLOT } from '../components/Messages';
import { dismiss, say } from '../messages';
import { infoKeptBy, infoKeptText } from '../infokept';
import { onTransferArrived, sendHint, sendTitle, sendToPhone, usePhoneLink } from '../transfer';
import { importAsked, jobList } from '../jobs';
import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { StatsGo } from '../components/StatsView';
import { createPortal } from 'react-dom';
import { open } from '@tauri-apps/plugin-dialog';
import { gridShown } from '../firstgrid';
import { api, DEFAULT_LOOK, inTauri, onEvent, thumbUrl, type DropSummary, type FolderCard, type ImportReport, type Item, type Kind, type Narrow, type AnimationDone, type ConvertDone, type CopyLinks, type ExportRequest, type FaceBox, type Merged, type Extracted, type LoginInfo, type StorageDone, type StorageInfo, type StorageProgress, type TagCount, type TrashView, type FolderBanner, type Viewed, takeLogin } from '../api';
import type { Nav } from '../App';
import { ActionBar, type BarAction } from '../components/ActionBar';
import { ConfirmDialog, ContextMenu, Dropdown, Modal, PromptDialog, type MenuItem } from '../components/Dialogs';
import { FolderPicker } from '../components/FolderPicker';
import { TagWindow } from '../components/TagWindow';
import { FolderLookDialog, FolderMark } from '../components/FolderLook';
import { ChartIcon, ClockIcon, CloseIcon, DiceIcon, EyeIcon, FolderIcon, GearIcon, GridIcon, HeartIcon, HelpIcon, ImportIcon, LeaveIcon, LockIcon, MoveIcon, PinIcon, ArrowIcon, ExportIcon, FaceIcon, PhoneIcon, PlayIcon, TwinIcon, ImagesIcon, NoteIcon, RailIcon, SortIcon, PlusIcon, RestoreIcon, SheetIcon, SparkleIcon, TagIcon, TrashIcon, UndoIcon, WeightIcon } from '../components/Icons';
import { FaceSortOffer } from '../components/FaceSort';
import { openSortAll } from '../facesort';
import type { RenameEntry } from '../components/RenameDialog';
import type { Memory } from '../components/Memories';
import { ShareDialog } from '../components/ShareDialog';
import type { WhyQuery } from '../components/WhyHere';
import { FOLDER_SORTS, placeIds, sortFolders, sortPinned, sortSteady, sortTree, updateSnap, type FolderSort, type SortSnap } from '../foldersort';
import { useFolderPrefs } from '../folderprefs';
import { MuseumHost, museumOpen, openFolderMuseum, openMuseum } from '../components/museum/launch';
import { openFolderRiver, openRiver, openVaultRiver, RiverHost, RiverIcon, riverOpen } from '../components/river/launch';
import { copyOut, noteClip, readOutside, savePastedPicture } from '../winclip';
import { bringBack, moveHome } from '../back';
import { maybeDragOut, lastDragOutError } from '../dragout';
import { openRect, revealInGrid, setLibraryReveal, sourceElement, visibleRect } from '../viewerflip';
import { bandPick, folderPick, MemberStore, inPlaceOf, nextAfter, returnPick, sameIds } from '../selection';
import { ExportDialog, LoginBanner, TaskCards, hasTaskCards } from '../components/Safety';
import { setHoveredCard } from '../components/CoverImg';
import { askFaceScan, kickFaceScanner, noteFaceProgress, onFaceProgress } from '../ml/facescan';
import { noteFolders } from '../folderbus';
import { EmptyPage } from './library/EmptyPage';
import { useTaskPart } from '../tasks';
import { folderFilters, prepareFolder, prepareFolders, prepareItems, whenPlanned, type PrepareRequest } from '../prepare';
import { Delete3DData, type Delete3DTarget } from '../components/Delete3DData';
import { Prepare3DDialog } from '../components/Prepare3D';
import { PrepareAllDialog } from '../components/PrepareAll';
import type { Want3d } from '../video3d';
import { SeparateFaces, type SeparateTarget } from '../components/SeparateFaces';
import { MediaGrid } from '../components/MediaGrid';
import { CoverFrameEditor } from '../components/CoverFrameEditor';
import { BannerPicker, FolderBannerView, useFolderBanner } from '../components/FolderBanner'; // folder banners
import { setPreviewCover } from '../previewgate';
import { ShortcutsDialog, useHelpKey } from '../components/Shortcuts';
import { TodaysPickCard, useTodaysPick } from '../components/TodaysPick';
import { setDropHandler } from '../drop';
import { startMoveDrag, targetFolder } from '../dragmove';
import { QuickLook } from '../components/QuickLook';
import {
  getAnchor, getScroll, getSideScroll, lastPlace, setAnchor as setScrollAnchor, loadViewPrefs, prefsKey, rememberPlace, setScroll, setSideScroll, setViewPrefs, viewKey, viewPrefsFor,
  rememberSelection, takeSelection, type LastPlace,
} from '../viewmemory';
import { dayGroups, monthGroups } from '../gridlayout';
import { bare, canFilter, pageQuery, withFilter } from '../filter';
import { playOrder, sortAgain, sortLabel as labelOf, sortsFor, usualSort, type SortBy } from '../libsort';
import { forgetSearches, noteSearch } from '../searches';
import { LEAVE_OUT } from '../components/LeftOutFolders';
import { fromItem, kickThumbnails, onItemsChanged, onThumb } from '../media';
import { beginStep, dropStep, endStep, whenImagesShown } from '../perf';
import { calmly, reuseSame, shallowSame, useSameList, useStableList } from '../calm';
import { useEvent } from '../useevent';
import { setFolderList } from '../folderstore';
import { markedNote, resetMarks, stillThere } from '../lookmarks';
import { animationText, convertText, resultShows } from '../toolresults';
import { onVaultClosed } from '../vaultclosed';
import { saveAppConfig, setFaceBoxes, useFaceBoxes, useViewerPrefs } from '../prefs';
import { panicKeyNow } from '../panickey';
import { formatBytes } from '../theme';
import { arrivedIds, setArrivedHost, showAction } from '../arrived';
import { openLibraryView } from '../folderlink';
import { dropFolderTag } from '../tagactions';
import { inFolderName, inPlace, noSpaceCopies, NO_FOLDER, toFolder } from '../words';
import { comesUp, howOften } from '../howoften';
import { duelPool } from '../viewerlogic';
import { beganAt, clearRedo, clearUndo, isRedoKey, plural, pushUndo, redoLast, redoText, undoLast, useRedoTop, useUndoTop, type Did } from '../undo';
import { lazyPart } from '../lazypart';
import { FaceToolsHost, faceToolOpen, openFaceTool } from '../components/facecrops/launch';
import { noLayerOpen, setScreenNav } from '../keylayers';
import { PROBLEM_MS, RESULT_MS, useAutoDismiss } from '../autodismiss';
import { requestLock } from '../keepopen';
import { setItemMenuProvider, setItemTrasher } from '../itemmenu';
import { loadShows } from '../slideshowmemory';
import { cleanSideWidth, SIDE_DEFAULT, SIDE_MAX, SIDE_RAIL, sideDrag, sideStep } from '../sidebarwidth';
import { keptText } from '../folderkeep';
import { FolderKeepDialog } from '../components/FolderKeepDialog';
import type { FoldersProtected, UnfinishedImport, ViewableDone } from '../api';

// Views and dialogs that load when first opened (lazypart.tsx).
const ContactSheet = lazyPart(() => import('../components/ContactSheet').then((m) => m.ContactSheet));
const LookAlikes = lazyPart(() => import('../components/LookAlikes').then((m) => m.LookAlikes));
const PeopleView = lazyPart(() => import('../components/People').then((m) => m.PeopleView));
const PersonAlso = lazyPart(() => import('../components/People').then((m) => m.PersonAlso));
const RenameDialog = lazyPart(() => import('../components/RenameDialog').then((m) => m.RenameDialog));
const QuickSort = lazyPart(() => import('../components/QuickSort').then((m) => m.QuickSort));
const TagManager = lazyPart(() => import('../components/TagManager').then((m) => m.TagManager));
const DeleteOriginalDialog = lazyPart(() => import('../components/OrganizeDialogs').then((m) => m.DeleteOriginalDialog));
const MergeDialog = lazyPart(() => import('../components/OrganizeDialogs').then((m) => m.MergeDialog));
const NamedElsewhere = lazyPart(() => import('../components/OrganizeDialogs').then((m) => m.NamedElsewhere));
const NoteDialog = lazyPart(() => import('../components/OrganizeDialogs').then((m) => m.NoteDialog));
const MemoriesView = lazyPart(() => import('../components/Memories').then((m) => m.MemoriesView));
const ConvertDialog = lazyPart(() => import('../components/ConvertDialog').then((m) => m.ConvertDialog));
const AnimationDialog = lazyPart(() => import('../components/AnimationDialog').then((m) => m.AnimationDialog));
const Duel = lazyPart(() => import('../components/Duel').then((m) => m.Duel));
const SlotMachine = lazyPart(() => import('../components/SlotMachine').then((m) => m.SlotMachine));
const WhyHere = lazyPart(() => import('../components/WhyHere').then((m) => m.WhyHere));
const StatsView = lazyPart(() => import('../components/StatsView').then((m) => m.StatsView));
const FaceWall = lazyPart(() => import('../components/facecrops/FaceWall').then((m) => m.FaceWall));

export type LibView = (
  | { kind: 'folders' }
  | { kind: 'folder'; id: number | null }
  | { kind: 'all' }
  | { kind: 'favourites' }
  | { kind: 'recent' }
  /** What the viewer showed last, last one first. */
  | { kind: 'viewed' }
  /** Everything by month; with `person`, only that person (person timeline). */
  | { kind: 'timeline'; person?: number }
  | { kind: 'trash'; folder?: number; name?: string }
  | { kind: 'stats' }
  /** `within`: only in this folder and its subfolders. */
  | { kind: 'search'; tags: string[]; names: string[]; people: number[]; within?: number }
  | { kind: 'people' }
  /** Groups of pictures that look the same (whole library or one folder). */
  | { kind: 'lookalikes'; folder: number | null; only?: number[]; onlyLabel?: string }
  /** Items that look like one item, most alike first. */
  | { kind: 'similar'; id: number; name: string }
  /** What an import or the phone just brought (arrived.ts). */
  | { kind: 'arrived'; lot: number }
  /** Videos you stopped watching part-way. */
  | { kind: 'continue' }
  /** Slideshows the app puts together. */
  | { kind: 'memories' }
) & {
  /** The Filter button's choices: part of the page, so Back and the tabs know them (filter.ts). */
  filter?: Narrow;
};

type Dialog =
  | { t: 'newFolder'; parent: number | null }
  | { t: 'moveFolder'; folder: FolderCard }
  /** `checking`: still looking for favourites and free copies inside (`keep`); `unsure`: that couldn't be found out. */
  | { t: 'deleteFolder'; folder: FolderCard; keep?: FoldersProtected; checking?: number; unsure?: boolean }
  | { t: 'delFaces'; folder: FolderCard }
  | { t: 'delFacesItems'; ids: number[]; what: string }
  | { t: 'delPreviews'; folders: FolderCard[] }
  | { t: 'folderTag'; folder: FolderCard }
  | { t: 'look'; folder: FolderCard }
  | { t: 'moveItems'; ids: number[] }
  | { t: 'tagItems'; ids: number[] }
  | { t: 'weight'; ids: number[]; current: number }
  | { t: 'archivePassword'; paths: string[]; target: number | null; summary: DropSummary; rest?: UnfinishedImport; next?: PasswordAsk[] }
  | { t: 'cover'; folder: FolderCard }
  | { t: 'coverFrame'; folder: number }
  | { t: 'banner'; folder: FolderCard }
  | { t: 'emptyTrash' }
  | { t: 'forever'; ids: number[]; folder: number | null; what: string }
  | ({ t: 'del3d' } & Delete3DTarget)
  | { t: 'prep3d'; what: string; items: Want3d[] }
  | { t: 'prepAll'; request: PrepareRequest }
  | { t: 'separate'; folder: { id: number; name: string }; items?: Item[]; what?: string }
  | { t: 'shortcuts' }
  | { t: 'sheet' }
  | { t: 'export'; request: Omit<ExportRequest, 'dest'>; what: string }
  | { t: 'fileInfo'; item: Item }
  | { t: 'deleteMany'; folders: FolderCard[]; items: number[]; keep?: FoldersProtected; checking?: number; unsure?: boolean }
  | { t: 'moveFolders'; folders: FolderCard[] }
  | { t: 'moveMixed'; folders: FolderCard[]; ids: number[] }
  | { t: 'renameMany'; entries: RenameEntry[] }
  | { t: 'freeCopy'; ids: number[] }
  | { t: 'deleteOriginal'; groups: [Item, Item[]][]; ids: number[]; folders: FolderCard[]; done?: (deleted: boolean) => void }
  | { t: 'merge'; folders: FolderCard[] }
  | { t: 'note'; folder: boolean; id: number; name: string; note: string | null }
  | { t: 'copies'; item: Item; list: Item[] }
  | { t: 'tags' }
  | { t: 'quickSort'; folder: FolderCard | null; only?: { ids: number[]; name: string } }
  | { t: 'duel'; items: Item[] }
  | { t: 'share'; ids: number[]; folders: number[]; what: string }
  | { t: 'convert'; items: Item[]; target?: 'mp4' | 'jpg' }
  | { t: 'animation'; items: Item[] }
  | { t: 'dragOut'; resolve: (ok: boolean) => void }
  | { t: 'extracted'; folder: FolderCard; x: Extracted }
  | { t: 'slots'; folder: FolderCard | null }
  | { t: 'why'; item: Item; query: WhyQuery };

let resumeOfferedFor: string | null = null;
/** An import that waits for the password of its archive. */
interface PasswordAsk { paths: string[]; target: number | null; summary: DropSummary; rest?: UnfinishedImport }
/** The first of these is asked for now, the others after it. */
const askPasswords = ([one, ...next]: PasswordAsk[]): Dialog | null => (one ? { t: 'archivePassword', ...one, next } : null);

onVaultClosed(() => {
  resumeOfferedFor = null;
});

/** Pages that show the picture grid. */
/** From here on, pasting offers copies that take no space. */
const BIG_COPY = 200e6;

const GRID_VIEWS = (v: LibView) => !['folders', 'stats', 'people', 'lookalikes', 'memories'].includes(v.kind);

interface LoadOpts {
  bg?: boolean; quiet?: boolean; around?: boolean;
  /** What you just did took the selected things off the page: the next one is selected (not after an undo, or coming back). */
  next?: boolean;
}

const KEEP_WAIT = 'Checking for favourites and copies that take no space inside…';
const KEEP_UNSURE = 'Couldn’t check whether favourites or copies that take no space are inside, so they go to the trash too.';

/** The videos and GIFs among these, for "Prepare 3D" (video3d.ts). */
function moving3d(list: Item[]): Want3d[] {
  return list
    .filter((i) => (i.kind === 'video' || i.kind === 'gif') && i.deletedAt == null)
    .map((i) => ({ id: i.id, kind: i.kind as 'video' | 'gif', name: i.name, width: i.width, height: i.height, durationMs: i.durationMs }));
}

export function Library({ nav, view, setView, refine = setView, history, reveal, tabs, frozen = false, covered = false }: {
  nav: Nav; view: LibView; setView: (v: LibView) => void;
  /** The same page with another filter (the history doesn't fill up with each choice: tabs.ts). */
  refine?: (v: LibView) => void;
  /** The viewer is open over the library: nothing changes, nothing plays, no keys (it stays mounted so its scroll and state are kept). */
  frozen?: boolean;
  /** Another screen (Settings, Multi-screen) is open: this one isn't drawn at all and does nothing, until it shows again. */
  covered?: boolean;
  history: { back: (past?: (v: LibView) => boolean) => boolean; forward: () => boolean; canBack: boolean; canForward: boolean };
  /** Scroll to and highlight this item (after coming back from the viewer, "show in folder"). */
  reveal: { id: number; n: number } | null;
  /** Tabs (tabs/TabHost): open a view in a new background tab. */
  tabs?: { open: (v: LibView) => void };
}) {
  // ---- tabs: hooks used by the tab host ----
  /** Middle-click opens a view in a new tab (in the background). */
  const middleView = (v: LibView) => ({
    onMouseDown: (e: React.MouseEvent) => {
      if (e.button === 1) e.preventDefault(); // no auto-scroll
    },
    onAuxClick: (e: React.MouseEvent) => {
      if (e.button === 1 && tabs) {
        e.preventDefault();
        tabs.open(v);
      }
    },
  });
  // ---- end tabs ----
  // ---- frozen under the viewer (viewerflip.ts) ----
  // Keys wake up a moment after the viewer closes, so the key that closed it
  // (Escape, Backspace) isn't also handled here.
  const [awake, setAwake] = useState(!frozen);
  const asleep = frozen || !awake;
  const asleepRef = useRef(asleep);
  asleepRef.current = asleep;
  useEffect(() => {
    if (frozen) {
      setAwake(false);
      return;
    }
    const t = setTimeout(() => setAwake(true), 0);
    return () => clearTimeout(t);
  }, [frozen]);
  const coveredRef = useRef(covered);
  coveredRef.current = covered;
  // ---- end frozen ----
  const s = nav.app.session!;
  const cfg = nav.app.config;
  const [folders, setFoldersRaw] = useState<FolderCard[]>([]);
  const [items, setItemsRaw] = useState<Item[]>([]);
  const [subfolders, setSubfoldersRaw] = useState<FolderCard[]>([]);
  // What you do yourself shows at once; changes from background work keep things in place (calm.ts).
  const bgList = useRef(false);
  const setItems = (f: Item[]) => { bgList.current = false; setItemsRaw(f); };
  const [folder, setFolderRaw] = useState<FolderCard | null>(null);
  const [trash, setTrashRaw] = useState<TrashView | null>(null);
  const [tags, setTagsRaw] = useState<TagCount[]>([]);
  const [picked, setPicked] = useState<Set<number>>(new Set());
  /** Items by id (a lookup, not a search through the list: with thousands selected, every redraw used to search the list once per selected item). */
  const itemIndex = useMemo(() => new Map(items.map((i) => [i.id, i])), [items]);
  /** What is selected: only ever things that are on the page now, so no action reaches one that can't be seen. */
  const selected = useMemo(() => {
    for (const id of picked) if (!itemIndex.has(id)) return new Set([...picked].filter((x) => itemIndex.has(x)));
    return picked;
  }, [picked, itemIndex]);
  // Folders are selected like items: click (Ctrl / Shift for more). The folder you open is selected.
  const [pickedFolders, setSelFoldersRaw] = useState<Set<number>>(new Set());
  /** …but not any more once things in it are selected: what is done to those must never take the folder around them. */
  const openHere = view.kind === 'folder' ? view.id : null;
  const selFolders = useMemo(() => (openHere != null && selected.size && pickedFolders.has(openHere) ? new Set([...pickedFolders].filter((id) => id !== openHere)) : pickedFolders), [pickedFolders, selected, openHere]);
  // The same ones again (each step of a rubber band, a click on what is selected): nothing draws again.
  const setSelected = useCallback((s: Set<number>) => setPicked((was) => (sameIds(was, s) ? was : s)), []);
  const setSelFolders = useCallback((s: Set<number>) => setSelFoldersRaw((was) => (sameIds(was, s) ? was : s)), []);
  const [folderAnchor, setFolderAnchor] = useState<number | null>(null);
  const [anchor, setAnchor] = useState<number | null>(null);
  // Each view remembers its own sort and items per row (kept in the vault).
  const viewerPrefs = useViewerPrefs();
  const vKey = prefsKey(view);
  const vp = viewPrefsFor(vKey);
  const [, setPrefsTick] = useState(0);
  // A sort that came with the page (a statistics row: "largest first"): for this visit only.
  const [visit, setVisit] = useState<{ key: string; sort?: SortBy } | null>(null);
  useEffect(() => setVisit((v) => (v && v.key !== vKey ? null : v)), [vKey]);
  const visitNow = visit?.key === vKey ? visit : null;
  const chosenSort = visitNow?.sort ?? vp.sort;
  const sort: SortBy = chosenSort ?? usualSort(view);
  const cols = vp.cols ?? (viewerPrefs.gridColumns || 5);
  /** Folder cards are a little bigger than the pictures: one fewer in a row. */
  const cardsPer = Math.max(1, cols - 1);
  const scrollMode = !!vp.scroll;
  const setScrollMode = (on: boolean) => { setViewPrefs(vKey, { scroll: on }); setPrefsTick((t) => t + 1); };
  const setSort = (o: SortBy) => { setViewPrefs(vKey, { sort: o }); setVisit((v) => v && { ...v, sort: undefined }); setPrefsTick((t) => t + 1); };
  const setFilter = useEvent((f: Narrow | undefined) => refine(withFilter(view, f)));
  /** With a filter: how many things the page has without it. */
  const [total, setTotalRaw] = useState<number | null>(null);
  /** Ctrl+F in a folder, or "Search in here…" in its menu: the search box opens for that folder. */
  const [seek, setSeek] = useState<SeekIn | null>(null);
  const vKeyRef = useRef(vKey);
  vKeyRef.current = vKey;
  const setCols = useCallback((n: number) => {
    const c = Math.min(12, Math.max(2, Math.round(n)));
    setViewPrefs(vKeyRef.current, { cols: c });
    saveColsLater(c); // also the default for views without their own
    setPrefsTick((t) => t + 1);
  }, []);
  // The views' own settings (sort, size…) come first, so the first grid is drawn with them
  // instead of with the defaults and then re-sorted.
  const [prefsReady, setPrefsReady] = useState(false);
  useEffect(() => {
    loadViewPrefs(s.path).catch(() => {}).finally(() => {
      setPrefsTick((t) => t + 1);
      setPrefsReady(true);
    });
  }, [s.path]);
  // Keyboard cursor in the grid, quick look, and the item to show.
  const [cursor, setCursor] = useState<number | null>(null);
  const [quick, setQuickRaw] = useState<number | null>(null);
  /** The same at once, before it is drawn: a key pressed in between must not reach the picture from before. */
  const quickNow = useRef<number | null>(null);
  const setQuick = useCallback((id: number | null) => {
    quickNow.current = id;
    setQuickRaw(id);
  }, []);
  /** Quick look on this one, and it is what is selected (null: closed). */
  const quickOn = useCallback((id: number | null) => {
    setQuick(id);
    if (id == null) return;
    setCursor(id);
    setAnchor(id);
    setSelected(new Set([id]));
  }, [setQuick, setSelected]);
  const [revealHere, setRevealHere] = useState<{ id: number; n: number } | null>(null);
  const [resume, setResume] = useState<LastPlace | null>(null);
  // "Where you left off" goes away by itself too (it is only an offer).
  useAutoDismiss(resume, () => setResume(null), PROBLEM_MS);
  const everyFolder = viewPrefsFor('folders').everyFolder ?? true;
  const setEveryFolder = (on: boolean) => { setViewPrefs('folders', { everyFolder: on }); setPrefsTick((t) => t + 1); };
  // Folded-up sidebar folders are remembered between visits.
  const [collapsed, setCollapsedRaw] = useState<Set<number>>(new Set());
  useEffect(() => {
    api.uiGet('sidebar-collapsed').then((v) => {
      if (!v) return;
      try {
        const ids = JSON.parse(v);
        if (Array.isArray(ids)) setCollapsedRaw(new Set(ids.filter((x) => typeof x === 'number')));
      } catch { /* old or broken value: start unfolded */ }
    }).catch(() => {});
  }, []);
  const setCollapsed = useCallback((f: (c: Set<number>) => Set<number>) => {
    setCollapsedRaw((c) => {
      const n = f(c);
      if (n !== c) api.uiSet('sidebar-collapsed', JSON.stringify([...n])).catch(() => {});
      return n;
    });
  }, []);
  // Folder sorting: the sidebar (every level and the pinned list) and the folder cards (foldersort.ts).
  const fprefs = useFolderPrefs(s.path);
  // Folder slideshows' own settings and where they stopped, ready before a slideshow starts.
  useEffect(() => void loadShows(s.path), [s.path]);
  const sideSort = fprefs.side;
  const cardSort: FolderSort = vp.folderSort ?? sideSort;
  const setCardSort = (o: FolderSort) => { setViewPrefs(vKey, { folderSort: o }); setPrefsTick((t) => t + 1); };
  const [dialogNow, setDialog] = useState<Dialog | null>(null);
  // Under another screen no window shows (one that an action opens meanwhile waits until the library is back).
  const dialog = covered ? null : dialogNow;
  // Problems go to the one message stack (messages.ts), above any dialog.
  const [error, setErrorRaw] = useState<string | null>(null);
  const setError = setErrorRaw;
  useEffect(() => {
    if (!error) return;
    say(error, 'problem');
    setErrorRaw(null);
  }, [error]);
  const [loading, setLoading] = useState(false);
  const [reports, setReports] = useState<ImportReport[]>([]);
  // ---- folder banners (begin) ----
  const [banner, reloadBanner] = useFolderBanner(view.kind === 'folder' ? folder : null);
  // Choosing what the banner shows (the item being repositioned).
  const [bannerEditOf, setBannerEditOf] = useState<number | null>(null);
  // Folders where face search was turned off (their subfolders too; faces.rs).
  useEffect(() => noteFolders(folders), [folders]);
  const [facesOff, setFacesOff] = useState<Set<number>>(() => new Set());
  // Folders where preview clips are turned off (their subfolders too; previewsoff.rs).
  const [previewsOff, setPreviewsOff] = useState<Set<number>>(() => new Set());
  const loadOffLists = useCallback(() => {
    api.facesOffFolders().then((l) => setFacesOff(new Set(l))).catch(() => {});
    api.previewsOffFolders().then((l) => setPreviewsOff(new Set(l))).catch(() => {});
  }, []);
  useEffect(loadOffLists, [loadOffLists]);
  const bannerEdit = banner != null && bannerEditOf === banner.media;
  useEffect(() => setBannerEditOf(null), [view]);
  const showBanner = view.kind === 'folder' && !!banner && !!folder && banner.folder === folder.id;
  /** Banners of folders other than the open one, as far as known (asked when their menu opens). */
  const bannerKnown = useRef(new Map<number, FolderBanner | null>());
  const bannerOf = (id: number): FolderBanner | null => (banner?.folder === id ? banner : bannerKnown.current.get(id) ?? null);
  const removeBanner = (f: FolderCard) => {
    const was = bannerOf(f.id);
    api.setBanner(f.id, null).then(() => {
      bannerKnown.current.set(f.id, null);
      if (was) did('Banner removed', () => api.setBanner(f.id, was.media, was.y).then(reloadBanner), () => api.setBanner(f.id, null).then(reloadBanner));
      reloadBanner();
    }, (err) => setError(errText(err)));
  };
  // ---- folder banners (end) ----
  const [ctx, setCtx] = useState<{ x: number; y: number; title: string; items: MenuItem[] } | null>(null);
  const [storage, setStorage] = useState<StorageInfo | null>(null);
  // Only whether packing runs (its progress shows in the jobs ring): progress messages don't redraw the library.
  const [storageJob, setStorageJob] = useState(false);
  const [storageMsg, setStorageMsg] = useState<StorageDone | null>(null);
  const [note, setNote] = useState<{ text: string; at: number; undone?: boolean } | null>(null);
  const [login, setLogin] = useState<LoginInfo | null>(() => takeLogin());
  const [lookTick, setLookTick] = useState(0);
  // Wi-Fi transfer: "Send to phone" in the menus (transfer.ts). Only whether the phone is there: progress doesn't redraw the library.
  const phone = usePhoneLink();
  // Cut / copy inside the library (Ctrl+X / Ctrl+C, then Ctrl+V).
  const [clipboard, setClipboard] = useState<{ mode: 'cut' | 'copy'; ids: number[]; folders: number[]; bytes: number } | null>(null);
  // How often each folder was a destination: "Move to" submenu and quick sort.
  const moveStats = useRef<Record<number, number>>({});
  /** …and the last ones, newest first: on top in the Move window. */
  const moveRecent = useRef<number[]>([]);
  useEffect(() => {
    api.uiGet('moveStats').then((v) => { if (v) moveStats.current = JSON.parse(v); }).catch(() => {});
    api.uiGet('moveRecent').then((v) => { if (v) moveRecent.current = JSON.parse(v); }).catch(() => {});
  }, [s.path]);
  const bumpMoveStat = (folder: number | null) => {
    if (folder == null) return;
    if (moveRecent.current[0] !== folder) {
      moveRecent.current = [folder, ...moveRecent.current.filter((id) => id !== folder)].slice(0, 12);
      api.uiSet('moveRecent', JSON.stringify(moveRecent.current)).catch(() => {});
    }
    moveStats.current = { ...moveStats.current, [folder]: (moveStats.current[folder] ?? 0) + 1 };
    api.uiSet('moveStats', JSON.stringify(moveStats.current)).catch(() => {});
  };
  // Faces on the grid (face boxes / face-aware tiles), by item.
  const [gridFaces, setGridFaces] = useState<Map<number, FaceBox[]>>(new Map());
  // Only whether a result card shows: progress messages don't redraw the library.
  const taskCards = useTaskPart(hasTaskCards);
  const undoTop = useUndoTop();
  const redoTop = useRedoTop();
  const [pick, dismissPick] = useTodaysPick(s.path);
  const preview = cfg.preview ?? 'hover';
  const shape = !!cfg.gridShape;
  const look = { ...DEFAULT_LOOK, ...(cfg.look ?? {}) };
  const faceBoxesOn = useFaceBoxes();
  const scroller = useRef<HTMLElement>(null);
  const side = useRef<HTMLElement>(null);
  const header = useRef<HTMLElement>(null);
  const root = useRef<HTMLDivElement>(null);
  const showItem = (id: number) => setRevealHere({ id, n: Date.now() });
  useEffect(() => {
    if (reveal) setRevealHere(reveal);
  }, [reveal]);
  /** The last one that was shown (or given up on). */
  const [revealedN, setRevealedN] = useState(0);
  const onRevealed = useCallback((n: number) => {
    setRevealedN(n);
    // It has the scroll position now: nothing puts the page's old one back.
    revealedOn.current = viewKRef.current;
    userScrolled.current = true;
    restoring.current = false;
  }, []);

  // Pop-up messages sit just under the top bar (its height changes when it wraps).
  useLayoutEffect(() => {
    const h = header.current;
    if (!h) return;
    const set = () => root.current?.style.setProperty('--top-h', `${h.offsetHeight}px`);
    const ro = new ResizeObserver(set);
    ro.observe(h);
    set();
    return () => ro.disconnect();
  }, []);

  // Scroll positions: each view keeps its own; the sidebar keeps its place.
  const viewK = viewKey(view);
  const viewKRef = useRef(viewK);
  viewKRef.current = viewK;
  const restoring = useRef(false);
  /** The page that was opened to show one item: its own old scroll position isn't put back. */
  const revealedOn = useRef<string | null>(null);
  // While a new view loads, scroll changes are not that view's position.
  useLayoutEffect(() => {
    restoring.current = true;
    revealedOn.current = null;
  }, [viewK]);
  useLayoutEffect(() => {
    const sd = side.current;
    if (sd) sd.scrollTop = getSideScroll();
    const onSide = () => sd && setSideScroll(sd.scrollTop);
    sd?.addEventListener('scroll', onSide, { passive: true });
    const sc = scroller.current;
    let frame = 0;
    let idle: ReturnType<typeof setTimeout> | null = null;
    const onMain = () => {
      if (!sc || restoring.current) return;
      setScroll(viewKRef.current, sc.scrollTop);
      // The anchor tile is looked for once the scrolling pauses, not every frame
      // (it measures every tile on screen, which forces a layout mid-scroll).
      const k = viewKRef.current;
      if (idle) clearTimeout(idle);
      idle = setTimeout(() => {
        idle = null;
        cancelAnimationFrame(frame);
        frame = requestAnimationFrame(() => {
          frame = 0;
          // (Another view by now: its tiles aren't the ones that were scrolled.)
          if (!restoring.current && viewKRef.current === k) setScrollAnchor(k, findAnchor(sc));
        });
      }, 250);
    };
    // Scrolling by hand ends any restoring still going on.
    const byHand = () => {
      userScrolled.current = true;
    };
    sc?.addEventListener('scroll', onMain, { passive: true });
    sc?.addEventListener('wheel', byHand, { passive: true });
    sc?.addEventListener('pointerdown', byHand, { passive: true });
    // (The keys that scroll count too, wherever the focus is.)
    const byKey = (e: KeyboardEvent) => {
      if (['PageUp', 'PageDown', 'Home', 'End', 'ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', ' '].includes(e.key)
        && !(e.target as HTMLElement).closest?.('input, textarea, select, [role=dialog]')) byHand();
    };
    window.addEventListener('keydown', byKey, true);
    return () => {
      window.removeEventListener('keydown', byKey, true);
      cancelAnimationFrame(frame);
      if (idle) clearTimeout(idle);
      sd?.removeEventListener('scroll', onSide);
      sc?.removeEventListener('scroll', onMain);
      sc?.removeEventListener('wheel', byHand);
      sc?.removeEventListener('pointerdown', byHand);
    };
  }, []);
  // The sidebar's content arrives a moment later; put it back where it was then.
  const sideRestored = useRef(false);
  useEffect(() => {
    const sd = side.current;
    if (!sd || sideRestored.current || !folders.length) return;
    sideRestored.current = true;
    sd.scrollTop = getSideScroll();
  }, [folders.length]);
  const userScrolled = useRef(false);
  const restoreScroll = useCallback(() => {
    const sc = scroller.current;
    if (!sc) return;
    const key = viewKRef.current;
    if (revealedOn.current === key) return;
    const top = getScroll(key);
    const anchor = getAnchor(key);
    restoring.current = true;
    userScrolled.current = false;
    // Put the remembered tile back at the same height on screen; things above it
    // (notices, folder cards, notes) may have appeared or gone since.
    const apply = () => {
      if (userScrolled.current || viewKRef.current !== key) return;
      const el = anchor ? sc.querySelector<HTMLElement>(anchor.sel) : null;
      if (el) sc.scrollTop += el.getBoundingClientRect().top - sc.getBoundingClientRect().top - anchor!.offset;
      else sc.scrollTop = top;
    };
    apply();
    requestAnimationFrame(() => {
      apply();
      requestAnimationFrame(apply);
    });
    setTimeout(() => {
      apply();
      restoring.current = false;
    }, 150);
    // Late arrivals (subfolder cards, covers) can still shift things a little.
    for (const ms of [400, 900]) setTimeout(() => {
      if (!restoring.current && !userScrolled.current) {
        restoring.current = true;
        apply();
        requestAnimationFrame(() => {
          restoring.current = false;
        });
      }
    }, ms);
  }, []);

  // Where you left off: remembered as you go, offered once after unlocking.
  useEffect(() => {
    rememberPlace({ view, item: revealHere?.id ?? null });
  }, [viewK, revealHere?.id]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => {
    if (resumeOfferedFor === s.path) return;
    resumeOfferedFor = s.path;
    lastPlace().then((p) => {
      if (p && p.view && viewKey(p.view) !== viewKey(view) && !['folders', 'stats'].includes(p.view.kind)) setResume(p);
    });
  }, [s.path]); // eslint-disable-line react-hooks/exhaustive-deps

  // "Tag them" and "Quick sort" on what an import or the phone brought.
  const trashThese = useRef<(ids: number[]) => Promise<unknown>>(async () => {});
  useEffect(() => {
    setArrivedHost({
      tag: (ids) => {
        // (Under the settings or multi-screen the window wouldn't show; over the viewer it does.)
        if (wasCovered.current) openLibraryView(null);
        setDialog({ t: 'tagItems', ids });
      },
      sort: (ids) => setDialog({ t: 'quickSort', folder: null, only: { ids, name: 'just added' } }),
      move: (ids) => {
        if (wasCovered.current) openLibraryView(null);
        setDialog({ t: 'moveItems', ids });
      },
      trash: (ids) => trashThese.current(ids),
      goOn: async (left) => {
        const ask: PasswordAsk[] = [];
        try {
          for (const u of left) {
            const summary = await api.inspectDrop(u.paths);
            if (!summary.files && !summary.archives.length) {
              say('The files of that import aren’t there now (is their drive plugged in?). It is offered again after the next unlock.', 'problem');
            } else if (!u.keepArchives && summary.archives.some((a) => a.needsPassword && (u.password || !a.zip))) {
              // (The password isn't kept, so it is asked for again. Not for a .zip that was to go in as it is.)
              ask.push({ paths: u.paths, target: u.target, summary, rest: u });
            } else {
              importAsked(await api.startImport(u.paths, u.target, null, u.archiveFolder, u.keepArchives, u.id));
            }
          }
        } catch (e) {
          setError(errText(e));
        }
        if (ask.length) setDialog(askPasswords(ask));
      },
    });
    return () => setArrivedHost(null);
  }, []);

  useEffect(() => {
    api.storageInfo().then(setStorage).catch(() => {});
    const a = onEvent<StorageProgress>('storage-progress', () => setStorageJob(true));
    const b = onEvent<StorageDone>('storage-done', (d) => {
      setStorageJob(false);
      setStorageMsg(d);
      api.storageInfo().then(setStorage).catch(() => {});
    });
    return () => {
      a.then((u) => u());
      b.then((u) => u());
    };
  }, []);
  // The login note goes away by itself unless wrong passwords were tried.
  useEffect(() => {
    if (!login || login.failed.length) return;
    const t = setTimeout(() => setLogin(null), 20_000);
    return () => clearTimeout(t);
  }, [login]);
  // (The undo history outlives this page: it goes when the vault locks, App.)

  const saveCfg = async (patch: Partial<typeof cfg>) => {
    await saveAppConfig((c) => ({ ...c, ...patch }));
    await nav.refresh();
  };

  /**
   * Load the page again. `bg`: because of background work (an import or a conversion
   * finished, thumbnails arrived): no "loading…", unchanged things keep their objects,
   * and what is on screen keeps its order (calm.ts). Views worked out from the
   * fingerprints (similar, look-alikes) aren't recomputed then.
   * `around` (with `quiet`): only the folders and tags, when the items on screen already show the change
   * (a favourite, a weight, a move out of here): a very large folder is many megabytes to ask for again.
   */
  /** Each load gets a number: an answer that arrives after a newer load started is dropped. */
  const loadGen = useRef(0);
  const itemLoads = useRef(0);
  const patchedMidway = useRef(false);
  /** The folder list as last loaded, and which request it came from (an older answer never replaces a newer one). */
  const foldersNow = useRef<FolderCard[]>([]);
  const foldersAsked = useRef(0);
  const foldersFrom = useRef(0);
  /** A fresh folder list: folders that didn't change keep their object, so only the changed ones draw again. */
  const applyFolders = useCallback((asked: number, fresh: FolderCard[]): FolderCard[] => {
    if (asked >= foldersFrom.current) {
      foldersFrom.current = asked;
      foldersNow.current = reuseSame(foldersNow.current, fresh, (x) => x.id, shallowSame);
      setFoldersRaw(foldersNow.current);
      setFolderList(foldersNow.current);
    }
    return foldersNow.current;
  }, []);
  /** The folder of the view before (to select it when you come back up out of it). */
  const cameFrom = useRef<number | null>(null);
  /** The view whose items are showing (set when its load finishes); `loadedView`: the same, for drawing. */
  const loadedFor = useRef<string | null>(null);
  /** The same, whatever its filter. */
  const loadedPage = useRef<string | null>(null);
  const [loadedView, setLoadedView] = useState<string | null>(null);
  /** Another page was opened and nothing of it is there yet: what still shows is the one you left, and no key acts on that. */
  const switchingNow = () => loadedFor.current !== viewKRef.current && loadedPage.current !== viewKey(bare(now.current.view));
  const load = useCallback(async (opts?: LoadOpts) => {
    const bg = !!opts?.bg;
    const key = viewKey(view);
    // `quiet`: after something you did (it already shows): no "loading…", and unchanged
    // things keep their objects so only what changed draws again (the order is fresh, though).
    const keep = bg || !!opts?.quiet;
    const asked = ++foldersAsked.current;
    // (Recently viewed: background work doesn't change it, and what you open now moves up the next time, not under the mouse.)
    if (keep && ((opts?.around && !patchedMidway.current) || view.kind === 'similar' || view.kind === 'lookalikes' || (bg && view.kind === 'viewed'))) {
      // Only the folders and tags then. (Not a load of the items: it doesn't push one aside that is still going on.)
      const page = await api.libraryPage(null, false).catch(() => null);
      if (!page) return;
      const f = applyFolders(asked, page.folders);
      setTagsRaw(page.tags);
      if (view.kind === 'folder' && viewKRef.current === key && loadedFor.current === key) {
        setFolderRaw(view.id == null ? null : f.find((x) => x.id === view.id) ?? null);
        setSubfoldersRaw((prev) => reuseSame(prev, f.filter((x) => x.parentId === view.id), (x) => x.id, shallowSame));
      }
      return;
    }
    const gen = ++loadGen.current;
    itemLoads.current++;
    patchedMidway.current = false;
    // Dropped when a newer load started, and when another folder is open by now: an action that finishes
    // after you clicked on (the library can be busy for seconds) must never fill the new folder with the old one's pictures.
    const stale = () => gen !== loadGen.current || viewKRef.current !== key;
    bgList.current = bg;
    const setSubfolders = (f: FolderCard[]) => !stale() && setSubfoldersRaw((prev) => (keep ? reuseSame(prev, f, (x) => x.id, shallowSame) : f));
    /** `all`: how many there are without the filter. */
    const setItems = (f: Item[], all: number | null = null) => {
      if (stale()) return;
      unselectGone.current(f, !!opts?.next);
      setItemsRaw((prev) => (keep ? reuseSame(prev, f, (x) => x.id, shallowSame) : f));
      setTotalRaw(all);
    };
    const setFolder = (f: FolderCard | null) => !stale() && setFolderRaw(f);
    const setTags = (t: TagCount[]) => !stale() && setTagsRaw(t);
    const setTrash = (t: TrashView | null) => !stale() && setTrashRaw(t);
    const setError = (e: string | null) => !stale() && setErrorRaw(e);
    if (!keep) setLoading(true);
    try {
      // A folder's own card and its subfolders come from the full folder
      // list, so the library works out every folder's counts once, not twice.
      const inFolder = view.kind === 'folder';
      const query = pageQuery(view);
      const all = view.filter && query ? api.countItems({ ...query, narrow: undefined }).catch(() => null) : null;
      // One call for folders, tags and the folder's items (and its focus).
      const page = await api.libraryPage(inFolder ? query : null, inFolder);
      const { tags: t, items: folderItems } = page;
      const f = applyFolders(asked, page.folders);
      setTags(t);
      setTrash(null);
      if (view.kind === 'folder' && folderItems) {
        const here = view.id == null ? null : f.find((x) => x.id === view.id) ?? null;
        if (view.id != null && !here) {
          // Gone meanwhile (deleted, merged; an old tab or Back): to All folders, not an error.
          if (!stale()) {
            setNote({ text: 'That folder no longer exists, so here are all folders.', at: 0 });
            setView({ kind: 'folders' });
          }
          return;
        }
        setFolder(here);
        setSubfolders(f.filter((x) => (x.parentId ?? null) === (view.id ?? null)));
        setItems(folderItems, await all);
        // (Background work already does this folder first: libraryPage's focusHere.)
      } else {
        setFolder(null);
        setSubfolders([]);
        if (view.kind === 'folders' || view.kind === 'stats' || view.kind === 'people') setItems([]);
        else if (view.kind === 'lookalikes') setLookTick((t) => t + 1); // the page fetches its groups
        else if (view.kind === 'memories') setItems([]);
        else if (query) {
          const list = await api.queryItems(query);
          setItems(list, await all);
        } else if (view.kind === 'continue' || view.kind === 'similar' || view.kind === 'arrived') {
          let list: Item[];
          if (view.kind === 'continue') list = await api.continueWatching();
          else if (view.kind === 'arrived') list = await api.itemsByIds(arrivedIds(view.lot));
          else {
            const [me, hits] = await Promise.all([api.getItem(view.id).catch(() => null), api.similarTo(view.id)]);
            list = [...(me && me.deletedAt == null ? [me] : []), ...hits.map((h) => h.item)];
          }
          // (A list with an order of its own: the filter picks from it.)
          if (!view.filter) setItems(list);
          else {
            const fits = new Set((await api.queryItems({ ids: list.map((i) => i.id), narrow: view.filter })).map((i) => i.id));
            setItems(list.filter((i) => fits.has(i.id)), list.length);
          }
        } else if (view.kind === 'trash' && view.folder != null) {
          // Inside a deleted folder. (Nothing left in it: back to the trash.)
          const list = await api.trashFolderItems(view.folder);
          if (!list.length) {
            if (!stale()) refine({ kind: 'trash' }); // (in its place: Back doesn't come here again)
            return;
          }
          setTrash({ folders: [], items: list, totalItems: list.length, totalBytes: list.reduce((s, i) => s + i.size, 0) });
          setItems(list);
        } else if (view.kind === 'trash') {
          const t2 = await api.trashView();
          setTrash(t2);
          setItems(t2.items);
        }
      }
    } catch (e) {
      setError(errText(e));
    } finally {
      itemLoads.current--;
      if (!stale()) {
        loadedFor.current = key;
        loadedPage.current = viewKey(bare(view));
        setLoadedView(key);
        // (Whichever load is the newest: one for background work can take over from the one that said "loading…".)
        setLoading(false);
      }
      // Background work may start now (firstgrid.ts).
      gridShown();
    }
  }, [view, applyFolders]);
  /**
   * Each time the page gets its items: what isn't among them any more (moved by an undo, a tag taken off in a search
   * for it, the old selection of a tab) doesn't stay selected. `next`: what you did took it away, so the next one is
   * selected, as after a move.
   */
  const unselectGone = useRef<(list: Item[], next: boolean) => void>(() => {});
  /**
   * The selection to put back (another tab, Back): only once the page has its items anew. Shown from memory it can
   * still have things that were moved away meanwhile, and those must not be what Delete takes.
   */
  const keptSelection = useRef<{ key: string; items: number[] } | null>(null);
  unselectGone.current = (list, next) => {
    const n = now.current;
    const here = new Set(list.map((i) => i.id));
    const gone = new Set([...n.selected].filter((id) => !here.has(id)));
    // (The newest selection, not the one drawn last.)
    setPicked((was) => {
      for (const id of was) if (!here.has(id)) return new Set([...was].filter((x) => here.has(x)));
      return was;
    });
    const back = keptSelection.current;
    if (back?.key === viewKRef.current) {
      keptSelection.current = null;
      const still = back.items.filter((id) => here.has(id));
      if (still.length) setPicked((was) => (was.size ? was : new Set(still)));
    }
    // Quick look goes on with the one that took its place.
    const q = quickNow.current;
    if (q != null && !here.has(q)) return quickOn(inPlaceOf(n.shown.map((i) => i.id), q, here));
    if (!next || !n.pickNext || !gone.size || gone.size < n.selected.size) return;
    const to = nextAfter(n.shown.map((i) => i.id).filter((id) => here.has(id) || gone.has(id)), gone);
    if (to == null) return;
    setSelected(new Set([to]));
    setAnchor(to);
    setCursor(to);
  };
  const loadRef = useRef(load);
  loadRef.current = load;
  /** Load the page that is open now again (never the one that was open when an action started). */
  const reload = useCallback((opts?: LoadOpts) => loadRef.current(opts), []);
  /** Load again because of background work, once you have paused (calm.ts). */
  const reloadCalmly = useCallback(() => calmly('library-reload', () => {
    // (Under another screen: it loads again when it shows.)
    if (!coveredRef.current) void reload({ bg: true });
  }), [reload]);

  // ---- the last views, shown at once (back/forward, tabs) ----
  // What each of the last few views showed is kept in memory; going back to one shows it at
  // once, and it is loaded again quietly behind (anything changed meanwhile then appears).
  const viewCache = useRef(new Map<string, { items: Item[]; total: number | null; folder: FolderCard | null; subfolders: FolderCard[]; trash: TrashView | null }>());
  useEffect(() => {
    // Only what was loaded for this very view (right after switching, the old view's items still show).
    if (loading || loadedFor.current !== viewK) return;
    const c = viewCache.current;
    c.delete(viewK);
    c.set(viewK, { items, total, folder, subfolders, trash });
    while (c.size > 12) c.delete(c.keys().next().value as string);
  }, [items, total, folder, subfolders, trash, loading]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    if (!prefsReady) return;
    let live = true;
    const cached = viewCache.current.get(viewKRef.current);
    if (cached) {
      loadedFor.current = viewKRef.current;
      loadedPage.current = viewKey(bare(view));
      setLoadedView(viewKRef.current);
      setLoading(false);
      setItemsRaw(cached.items);
      setTotalRaw(cached.total);
      setFolderRaw(cached.folder);
      setSubfoldersRaw(cached.subfolders);
      setTrashRaw(cached.trash);
    }
    // Switching tabs puts back that tab's selection (its items: when they have come, see keptSelection).
    const kept = takeSelection(viewKRef.current);
    keptSelection.current = kept?.items.length ? { key: viewKRef.current, items: kept.items } : null;
    setSelected(new Set());
    setAnchor(null);
    setCursor(null);
    setQuick(null);
    // The folder you are in is the selected folder (so the sidebar shows one thing, and Delete works on it).
    const here = view.kind === 'folder' && view.id != null ? view.id : null;
    // Coming up out of a subfolder (Back, Up, the breadcrumb): that subfolder is selected, as in
    // Explorer, so you keep your place among its sisters.
    const from = cameFrom.current;
    cameFrom.current = here;
    const parentOfFrom = from != null ? folders.find((f) => f.id === from)?.parentId ?? null : undefined;
    const outOf = !kept && from != null && parentOfFrom !== undefined && (view.kind === 'folder' || view.kind === 'folders') && parentOfFrom === here ? from : null;
    setSelFolders(kept ? new Set(kept.folders) : outOf != null ? new Set([outOf]) : here != null ? new Set([here]) : new Set());
    setFolderAnchor(outOf ?? here);
    if (outOf != null) {
      setTimeout(() => {
        if (live) scroller.current?.querySelector<HTMLElement>(`[data-card="${outOf}"]`)?.scrollIntoView({ block: 'nearest' });
      }, 60);
    }
    // Timing panel (perf.ts): the page, then its first thumbnails.
    const what = viewTitle(view, null);
    beginStep('Open view', what);
    dropStep('First thumbnails');
    // Shown from memory: loaded again quietly (no "loading…", unchanged tiles stay as they are).
    if (cached) requestAnimationFrame(() => live && restoreScroll());
    (cached ? load({ quiet: true }) : load()).then(() => {
      if (!live) return dropStep('Open view');
      restoreScroll();
      endStep('Open view');
      beginStep('First thumbnails', what);
      whenImagesShown(scroller.current, () => live && endStep('First thumbnails'));
    });
    return () => {
      live = false;
    };
  }, [load, restoreScroll, prefsReady]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    const back = keptSelection.current;
    rememberSelection(viewKRef.current, back?.key === viewKRef.current && !picked.size ? back.items : picked, selFolders);
  }, [picked, selFolders]);
  /** How many things are not in a folder (they wait to be sorted). */
  const [loose, setLoose] = useState(0);
  useEffect(() => {
    let live = true;
    api.countItems({ folder: null }).then((n) => live && setLoose(n ?? 0), () => {});
    return () => {
      live = false;
    };
  }, [folders, s.items]);
  // Remember when each folder was opened (the "Recently opened" sort).
  const openedId = view.kind === 'folder' ? view.id : null;
  const markOpened = fprefs.markOpened;
  useEffect(() => {
    if (openedId != null) markOpened(openedId);
  }, [openedId, markOpened]);

  // Folder covers appear as soon as their first thumbnail is made (each cover
  // loads again by itself: thumbver.ts); the folder list follows once you pause.
  useEffect(() => onThumb(() => calmly('library-folders', () => {
    if (coveredRef.current) return;
    const asked = ++foldersAsked.current;
    api.folders().then((f) => applyFolders(asked, f)).catch(() => {});
  })), [applyFolders]);
  // A rotation saved in the viewer changes an item's shape: load again once the viewer closes.
  const itemsStale = useRef(false);
  const hiddenNow = useRef(frozen);
  hiddenNow.current = frozen;
  useEffect(() => {
    let t: ReturnType<typeof setTimeout> | null = null;
    const off = onItemsChanged(() => {
      itemsStale.current = true;
      // (The viewer is closed already: what it was still saving came after that load.)
      t ??= setTimeout(() => {
        t = null;
        if (hiddenNow.current || wasCovered.current || !itemsStale.current) return;
        itemsStale.current = false;
        void reload({ quiet: true, bg: true });
      }, 100);
    });
    return () => {
      off();
      if (t) clearTimeout(t);
    };
  }, [reload]);
  useEffect(() => {
    if (frozen || !itemsStale.current || wasCovered.current) return;
    itemsStale.current = false;
    void reload({ quiet: true });
  }, [frozen]); // eslint-disable-line react-hooks/exhaustive-deps

  // Under another screen: windows and menus are closed (they would hold the keyboard there). Showing again:
  // whatever was changed meanwhile is loaded quietly, everything else is as it was.
  const wasCovered = useRef(covered);
  useEffect(() => {
    if (covered) {
      wasCovered.current = true;
      if (dialogNow?.t === 'dragOut') dialogNow.resolve(false);
      if (dialogNow?.t === 'deleteOriginal') dialogNow.done?.(false);
      setDialog(null);
      setCtx(null);
      setQuick(null);
      return;
    }
    if (!wasCovered.current) return;
    wasCovered.current = false;
    itemsStale.current = false;
    void reload({ quiet: true });
    reloadBanner();
    loadOffLists();
    api.storageInfo().then(setStorage).catch(() => {});
  }, [covered]); // eslint-disable-line react-hooks/exhaustive-deps

  // ---- undo -------------------------------------------------------------------------------

  /** Record an action that can be undone, and say what happened. */
  const did: Did = (label, undo, redo, began) => {
    pushUndo(label, undo, redo, began);
    setNote({ text: label, at: Date.now() });
  };
  /** After an undo or a redo: what shows here follows. */
  const changedBack = async () => {
    reloadBanner();
    // (Look-alikes: what came back joins its group again.)
    setLookTick((t) => t + 1);
    await reload({ quiet: true });
    nav.refresh().catch(() => {});
  };
  const undo = useCallback(async (): Promise<boolean> => {
    try {
      const label = await undoLast();
      if (label) {
        setNote({ text: `Undone: ${label}`, at: 0, undone: true });
        await changedBack();
      }
      return !!label;
    } catch (e) {
      setError(`Couldn't undo: ${errText(e)}`);
      void reload({ quiet: true });
      return false;
    }
  }, [reload]); // eslint-disable-line react-hooks/exhaustive-deps
  /** Ctrl+Y: what was undone last, done again. */
  const redo = useCallback(async (): Promise<boolean> => {
    try {
      const r = await redoLast();
      setNote({ text: redoText(r), at: r?.done ? Date.now() : 0 });
      if (r?.done) await changedBack();
      return !!r?.done;
    } catch (e) {
      setError(`Couldn't do it again: ${errText(e)}`);
      void reload({ quiet: true });
      return false;
    }
  }, [reload]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      // Anything open on top (a menu, a dialog, the museum, the river…) has the keys (keylayers.ts).
      if (e.defaultPrevented && e.key.startsWith('Arrow')) return; // the sidebar used it
      if (asleepRef.current || !noLayerOpen() || museumOpen() || riverOpen() || faceToolOpen() || (e.target as HTMLElement).closest('input, textarea, select, [role=dialog]')) return;
      // The face wall shows instead of the grid: what is selected there can't be seen, so no selection keys.
      const hiddenSel = keyActions.current.selectionHidden();
      if (keyActions.current.switching() && (['Delete', 'F2', 'Enter'].includes(e.key) || (e.key.startsWith('Arrow') && !e.altKey) || ((e.ctrlKey || e.metaKey) && ['a', 'x', 'c'].includes(e.key.toLowerCase())))) {
        e.preventDefault();
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'z' && !e.shiftKey) {
        e.preventDefault();
        if (!e.repeat) undo(); // (one press, one step: held down it would go on and on)
      } else if (isRedoKey(e)) {
        e.preventDefault();
        if (!e.repeat) redo();
      } else if (hiddenSel && (e.key === 'Delete' || e.key === 'F2' || ((e.ctrlKey || e.metaKey) && ['a', 'x', 'c'].includes(e.key.toLowerCase())))) {
        return;
      } else if (e.key === 'Delete' && keyActions.current.anySelected()) {
        e.preventDefault();
        if (!e.repeat) keyActions.current.del();
      } else if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && ['x', 'c', 'v'].includes(e.key.toLowerCase())) {
        e.preventDefault();
        const k = e.key.toLowerCase();
        if (k === 'v') keyActions.current.paste();
        else if (keyActions.current.anySelected()) keyActions.current.clip(k === 'x' ? 'cut' : 'copy');
      } else if (e.key === 'F2' && keyActions.current.anySelected()) {
        e.preventDefault();
        keyActions.current.rename();
      } else if (e.key === 'Enter' && !e.ctrlKey && !e.altKey && keyActions.current.openFolder()) {
        e.preventDefault();
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'a' && !e.shiftKey) {
        e.preventDefault();
        keyActions.current.selectAll();
      } else if (e.key === 'Escape' && keyActions.current.anySelected()) {
        keyActions.current.selectNone();
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'f') {
        e.preventDefault();
        keyActions.current.find();
      } else if (e.key.toLowerCase() === 'f' && !e.ctrlKey && !e.altKey && !e.metaKey && !hiddenSel && keyActions.current.favourite(e.repeat)) {
        // (In the folder list F still jumps to a folder starting with F.)
        e.preventDefault();
      } else if (e.key.toLowerCase() === 't' && !e.ctrlKey && !e.altKey && !e.metaKey && !hiddenSel && !e.repeat && keyActions.current.tags()) {
        // (The same in the folder list: T goes to the T's.)
        e.preventDefault();
      } else if (!e.altKey && !e.ctrlKey && !e.metaKey && e.key.startsWith('Arrow') && keyActions.current.cardArrow(e.key, e.shiftKey)) {
        e.preventDefault();
      } else if (e.altKey && e.key === 'ArrowUp') {
        e.preventDefault();
        keyActions.current.up();
      } else if (e.altKey && (e.key === 'ArrowLeft' || e.key === 'ArrowRight')) {
        e.preventDefault();
        if (e.key === 'ArrowLeft') keyActions.current.back();
        else keyActions.current.forward();
      } else if (e.key === 'Backspace' && !e.ctrlKey && !e.altKey) {
        e.preventDefault();
        keyActions.current.back();
      } else if (e.key.length === 1 && /[\p{L}\p{N}]/u.test(e.key) && !e.ctrlKey && !e.altKey && !e.metaKey) {
        keyActions.current.typeJump(e.key);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [undo, redo]);
  /** Quick sort while it is open: it keeps its own list of what was done. */
  const sortSteps = useRef<{ undo: () => void; redo: () => void } | null>(null);
  const [noteHover, setNoteHover] = useState(false);
  // The library's cards show in the app's one message column (components/Messages.tsx).
  const [noteSlot, setNoteSlot] = useState<HTMLElement | null>(null);
  useEffect(() => setNoteSlot(document.getElementById(MESSAGE_SLOT)), []);
  // Results and problems close by themselves after a while (hovering keeps them open).
  useAutoDismiss(storageMsg, () => setStorageMsg(null), storageMsg && !storageMsg.ok ? PROBLEM_MS : RESULT_MS, noteHover || covered);
  useAutoDismiss(reports.length ? reports[0].job : null, () => setReports((rs) => rs.slice(1)), reports[0]?.failed.length || reports[0]?.ids?.length ? PROBLEM_MS : RESULT_MS, noteHover || covered);
  useEffect(() => {
    if (!note || noteHover || covered) return;
    const t = setTimeout(() => setNote(null), 8000);
    return () => clearTimeout(t);
  }, [note, noteHover, covered]);

  const colsRef = useRef(cols);
  colsRef.current = cols;
  // Ctrl + mouse wheel: fewer (bigger) or more (smaller) items per row.
  useEffect(() => {
    const el = scroller.current;
    if (!el) return;
    let acc = 0;
    const onWheel = (e: WheelEvent) => {
      if (!e.ctrlKey) return;
      e.preventDefault();
      acc += e.deltaY;
      if (Math.abs(acc) < 40) return;
      const step = acc > 0 ? 1 : -1;
      acc = 0;
      setCols(colsRef.current + step);
    };
    el.addEventListener('wheel', onWheel, { passive: false });
    return () => el.removeEventListener('wheel', onWheel);
  }, [setCols]);

  const showHelp = useCallback(() => {
    if (!asleepRef.current) setDialog({ t: 'shortcuts' });
  }, []);
  useHelpKey(showHelp);

  // ---- actions (all undoable) --------------------------------------------------------------

  // Items fetched from selected folders (so undo knows their old values).
  const known = useRef(new Map<number, Item>());
  const itemById = (id: number) => itemIndex.get(id) ?? known.current.get(id);

  /** What is open and selected right now, for actions that had to wait for an answer first. */
  const now = useRef({ view, shown: [] as Item[], selected, selFolders, anchor, cursor, pickNext: false });

  /** `around`: the items on screen show the change already (LoadOpts). */
  const act = async (fn: () => Promise<unknown>, opts?: { around?: boolean }) => {
    try {
      await fn();
      // (With a filter on, what changed may not belong here any more: the items are asked for again.)
      await reload({ quiet: true, next: true, around: opts?.around && !now.current.view.filter });
    } catch (e) {
      setError(errText(e));
      // Anything shown ahead of time goes back to how it really is.
      void reload({ quiet: true });
    }
  };
  /** What is on this page doesn't depend on names, notes or tags (a search or a filter may). */
  const pageStays = () => now.current.view.kind !== 'search' && !now.current.view.filter;
  /** Tags changed: they don't show on the tiles, so the items are only asked for again where the page depends on them. */
  const tagsChanged = (next = false) => void reload({ quiet: true, next, around: pageStays() });
  /** These got another name or note: only they are looked at again (the page sorts itself), unless it depends on that. */
  const wordsChanged = async (ids: number[]) => {
    const now = ids.length && pageStays() ? await api.itemsByIds(ids).catch(() => null) : [];
    const fresh = new Map(now?.map((i) => [i.id, i]));
    patchItems([...fresh.keys()], (i) => ({ ...i, name: fresh.get(i.id)!.name, note: fresh.get(i.id)!.note }));
    await reload({ quiet: true, around: !!now && pageStays() });
  };
  /** A folder got a new cover: then the cover editor opens, to choose what part shows. */
  const coverSet = (folderId: number, media: number) => act(async () => {
    await api.setCover(folderId, media);
    setDialog({ t: 'coverFrame', folder: folderId });
  });

  /**
   * Show a change at once (before the backend has it): `patch` gives the item's new
   * look, or null when it leaves this view. The quiet reload afterwards puts right
   * anything that came out differently.
   */
  const patchItems = (ids: number[], patch: (i: Item) => Item | null) => {
    const set = new Set(ids);
    if (itemLoads.current) patchedMidway.current = true;
    setItemsRaw((prev) => {
      let changed = false;
      const out: Item[] = [];
      for (const i of prev) {
        if (!set.has(i.id)) {
          out.push(i);
          continue;
        }
        changed = true;
        const n = patch(i);
        if (n) out.push(n);
      }
      return changed ? out : prev;
    });
  };
  /**
   * These leave the page (deleted, moved away): gone at once, and when they were what is selected, the next
   * one is (selection.ts nextAfter), so a folder can be gone through with the keyboard. Returns how to
   * take the new selection back (the action failed, or was cancelled).
   */
  const takeAway = (ids: number[]): (() => void) => {
    const n = now.current;
    const at = viewKRef.current;
    const gone = new Set(ids);
    patchItems(ids, () => null);
    const q = quickNow.current;
    if (q != null && gone.has(q)) {
      const to = inPlaceOf(n.shown.map((i) => i.id), q, { has: (id) => !gone.has(id) });
      quickOn(to);
      return () => {
        if (viewKRef.current === at && to != null && quickNow.current === to) quickOn(q);
      };
    }
    const rest = new Set([...n.selected].filter((id) => !gone.has(id)));
    if (rest.size === n.selected.size) return () => {};
    if (rest.size || !n.pickNext) setSelected(rest);
    else {
      const next = nextAfter(n.shown.map((i) => i.id), gone);
      setSelected(new Set(next == null ? [] : [next]));
      setAnchor(next);
      setCursor(next);
      setSelFolders(new Set());
    }
    return () => {
      if (viewKRef.current !== at) return;
      setSelected(n.selected);
      setAnchor(n.anchor);
      setCursor(n.cursor);
      setSelFolders(n.selFolders);
    };
  };
  /**
   * The folder each of these is in now, for undo. What this page doesn't know (cut in another folder, opened
   * from elsewhere) is asked for: "not known" must never be taken for "Top level".
   */
  const homesOf = async (ids: number[]): Promise<Map<number | null, number[]>> => {
    const home = new Map<number, number | null>();
    const ask: number[] = [];
    for (const id of ids) {
      const it = itemIndex.get(id);
      if (it) home.set(id, it.folderId ?? null);
      else ask.push(id);
    }
    if (ask.length) for (const it of await api.itemsByIds(ask)) home.set(it.id, it.folderId ?? null);
    return groupBy(ids.filter((id) => home.has(id)), (id) => home.get(id)!);
  };
  /** A folder's name for messages, also of one made a moment ago. */
  const nameOfFolder = (id: number) => foldersNow.current.find((f) => f.id === id)?.name ?? folders.find((f) => f.id === id)?.name ?? 'folder';
  /** Pages where the items stay on the list when they move to another folder, just with another home. */
  const staysWhenMoved = view.kind === 'all' || view.kind === 'favourites' || view.kind === 'recent' || view.kind === 'arrived' || view.kind === 'viewed' || view.kind === 'continue' || (view.kind === 'timeline' && view.person == null);
  const moveItems = async (ids: number[], target: number | null) => {
    const before = await homesOf(ids);
    // They leave the folder on screen right away (the next picture is selected), or just change home.
    const leave = view.kind === 'folder' && view.id !== target;
    const putBack = leave ? takeAway(ids) : undefined;
    if (staysWhenMoved) patchItems(ids, (i) => ({ ...i, folderId: target }));
    await api.moveItems(ids, target).catch((e) => {
      putBack?.();
      void reload({ quiet: true });
      throw e;
    });
    bumpMoveStat(target);
    did(`Moved ${plural(ids.length, 'item')} ${toFolder(target === null ? null : nameOfFolder(target), ids.length)}`, () => moveHome(before), () => api.moveItems(ids, target));
    await reload({ quiet: true, next: true, around: (leave || staysWhenMoved) && !view.filter });
  };
  const setFav = (ids: number[], on: boolean) => act(async () => {
    const before = groupBy(ids, (id) => !!itemById(id)?.favourite);
    // (Off the Favourites page: it leaves that page, and the next one is selected.)
    const putBack = view.kind === 'favourites' && !on ? takeAway(ids) : undefined;
    if (!putBack) patchItems(ids, (i) => ({ ...i, favourite: on }));
    await api.setFavourite(ids, on).catch((e) => {
      putBack?.();
      throw e;
    });
    did(on ? `Added ${plural(ids.length, 'item')} to favourites` : `Removed ${plural(ids.length, 'item')} from favourites`, async () => {
      for (const [f, g] of before) await api.setFavourite(g, f);
    }, () => api.setFavourite(ids, on));
  }, { around: !(view.kind === 'favourites' && on) });
  const setWeight = async (ids: number[], w: number) => {
    const before = groupBy(ids, (id) => itemById(id)?.weight ?? 1);
    patchItems(ids, (i) => ({ ...i, weight: w }));
    await api.setWeight(ids, w).catch((e) => {
      void reload({ quiet: true });
      throw e;
    });
    did(`${plural(ids.length, 'item')} ${comesUp(w, ids.length !== 1)}`, async () => {
      for (const [old, g] of before) await api.setWeight(g, old);
    }, () => api.setWeight(ids, w));
    await reload({ quiet: true, next: true, around: !view.filter });
  };
  /** Originals about to be deleted that have free copies (not being deleted too). */
  const originalsWithCopies = async (ids: number[]): Promise<[Item, Item[]][]> => {
    const cands = ids.filter((id) => {
      const it = itemById(id);
      return !it || (it.copyOf == null && it.linked);
    });
    if (!cands.length) return [];
    const set = new Set(ids);
    const res = await api.freeCopiesOf(cands);
    const out: [Item, Item[]][] = [];
    for (const [o, cs] of res) {
      const rest = cs.filter((c) => !set.has(c.id));
      if (rest.length) out.push([itemById(o) ?? (await api.getItem(o)), rest]);
    }
    return out;
  };
  /** Delete things, asking first what to do with free copies of originals. */
  const askTrash = async (fs: FolderCard[], ids: number[]) => {
    const groups = ids.length ? await originalsWithCopies(ids).catch(() => []) : [];
    if (groups.length) {
      setDialog({ t: 'deleteOriginal', groups, ids, folders: fs });
      return;
    }
    await deleteMany(fs, ids);
  };
  const trashItems = (ids: number[]) => askTrash([], ids);
  trashThese.current = trashItems;
  /**
   * Before folders go to the trash: do they hold favourites or free copies? Then the question offers to keep them.
   * The question shows at once; its Delete stays off until that answer is there (a busy library can take a while,
   * and nothing on screen looked like the key wasn't heard). The answer only counts for this very question.
   */
  const keepAsked = useRef(0);
  const askFolderTrash = (d: { t: 'deleteFolder'; folder: FolderCard } | { t: 'deleteMany'; folders: FolderCard[]; items: number[] }) => {
    const ids = d.t === 'deleteFolder' ? [d.folder.id] : d.folders.map((f) => f.id);
    if (!ids.length) {
      setDialog(d);
      return;
    }
    const checking = ++keepAsked.current;
    setDialog({ ...d, checking });
    const answer = (more: { keep?: FoldersProtected; unsure?: boolean }) => setDialog((cur) =>
      ((cur?.t === 'deleteFolder' || cur?.t === 'deleteMany') && cur.checking === checking ? { ...cur, checking: undefined, ...more } : cur));
    api.foldersProtected(ids).then((p) => answer(p.total > 0 ? { keep: p } : {}), () => answer({ unsure: true }));
  };
  /** "Keep them": the folders' other items (and subfolders with nothing kept) to the trash; Ctrl+Z brings them back. */
  const trashFoldersKeeping = async (fs: FolderCard[], items: number[] = []) => {
    const ids = fs.map((f) => f.id);
    const r = await api.deleteFoldersKeeping(ids);
    let stamp = r.stamp;
    did(keptText(r), () => api.restoreTrashed(ids, stamp), async () => { stamp = (await api.deleteFoldersKeeping(ids)).stamp; });
    setSelFolders(new Set());
    setSelected(new Set());
    // (A folder that went to the trash and is open: back to where it was, top-most first.)
    const gone = new Set(r.gone);
    if (!leaveDeleted(folders.filter((f) => gone.has(f.id)).sort((a, b) => a.depth - b.depth))) await reload({ quiet: true });
    nav.refresh().catch(() => {});
    // Items picked on their own go as usual (asking about their free copies).
    if (items.length) await askTrash([], items);
  };
  /** The picture on the banner went to the trash: the banner is asked for again. */
  const noteBannerGone = (ids: number[]) => {
    if (banner && ids.includes(banner.media)) reloadBanner();
  };
  const trashFolder = async (f: FolderCard) => {
    await api.deleteFolder(f.id);
    did(`Moved “${f.name}” to the trash`, () => bringBack([], [f.id]), () => api.deleteFolder(f.id));
    if (!leaveDeleted([f])) await reload({ quiet: true });
    nav.refresh().catch(() => {});
  };
  const moveFolder = async (f: FolderCard, parent: number | null) => {
    await api.moveFolder(f.id, parent);
    did(`Moved “${f.name}”`, () => api.moveFolder(f.id, f.parentId), () => api.moveFolder(f.id, parent));
    await reload({ quiet: true });
  };
  const setPinned = (f: FolderCard, on: boolean) => act(async () => {
    await api.setPinned(f.id, on);
    did(on ? `Pinned “${f.name}”` : `Unpinned “${f.name}”`, () => api.setPinned(f.id, !on), () => api.setPinned(f.id, on));
  });
  const setLook = async (f: FolderCard, color: string | null, emoji: string | null) => {
    await api.setFolderLook(f.id, color, emoji);
    did(`Changed the look of “${f.name}”`, () => api.setFolderLook(f.id, f.color, f.emoji), () => api.setFolderLook(f.id, color, emoji));
    await reload({ quiet: true });
  };
  const restoreItems = (ids: number[]) => act(async () => {
    const { there, homeless } = await api.restoreItems(ids);
    did(`Restored ${plural(there, 'item')}${homeless ? ` (${homeless} outside the folders: ${homeless === 1 ? 'its' : 'their'} folder is gone)` : ''}`, () => api.deleteItems(ids), () => api.restoreItems(ids));
    setSelected(new Set());
    nav.refresh().catch(() => {});
  });
  const restoreFolder = (id: number, name: string) => act(async () => {
    await api.restoreFolder(id);
    did(`Restored “${name}”`, () => api.deleteFolder(id), () => api.restoreFolder(id));
    nav.refresh().catch(() => {});
  });

  // The Delete key acts on the current selection.
  const keyActions = useRef({
    selected, del: () => {}, selectAll: () => {}, selectNone: () => {}, back: () => {}, forward: () => {}, typeJump: (_k: string) => {},
    anySelected: () => false as boolean, openFolder: () => false as boolean, rename: () => {}, selectionHidden: () => false as boolean,
    cardArrow: (_k: string, _shift: boolean) => false as boolean, up: () => {}, switching: () => false as boolean,
    clip: (_m: 'cut' | 'copy') => {}, paste: () => {}, find: () => {}, favourite: (_held: boolean) => false as boolean, tags: () => false as boolean,
  });
  keyActions.current = {
    selected,
    selectionHidden: () => faceWall,
    switching: switchingNow,
    // Arrow keys move between folder cards too (like items); down from the last row goes on into the items.
    cardArrow: (k: string, shift: boolean) => {
      if (selected.size || selFolders.size !== 1) return false;
      const [id] = selFolders;
      const i = cards.findIndex((c) => c.id === id);
      if (i < 0) return false;
      const per = cardsPer;
      const j = k === 'ArrowLeft' ? i - 1 : k === 'ArrowRight' ? i + 1 : k === 'ArrowUp' ? i - per : i + per;
      if (j >= cards.length && k === 'ArrowDown' && gridView && shown.length && Math.floor(i / per) === Math.floor((cards.length - 1) / per)) {
        setSelFolders(new Set());
        setSelected(new Set([shown[0].id]));
        setAnchor(shown[0].id);
        setCursor(shown[0].id);
        return true;
      }
      const n = Math.max(0, Math.min(cards.length - 1, j));
      const next = cards[n];
      if (shift && folderAnchor != null) {
        const a = cards.findIndex((c) => c.id === folderAnchor);
        if (a >= 0) {
          const [lo, hi] = a < n ? [a, n] : [n, a];
          setSelFolders(new Set(cards.slice(lo, hi + 1).map((c) => c.id)));
          document.querySelector<HTMLElement>(`[data-card="${next.id}"]`)?.scrollIntoView({ block: 'nearest' });
          return true;
        }
      }
      setSelFolders(new Set([next.id]));
      setFolderAnchor(next.id);
      document.querySelector<HTMLElement>(`[data-card="${next.id}"]`)?.scrollIntoView({ block: 'nearest' });
      return true;
    },
    // Only the folder you are in (it shows as selected) doesn't count: Ctrl+C / Ctrl+X / F2
    // would otherwise copy, cut or rename the folder around you (Delete already guarded this).
    anySelected: () => selected.size > 0 || (selFolders.size > 0 && !(view.kind === 'folder' && selFolders.size === 1 && selFolders.has(view.id ?? -1))),
    rename: () => askRename(),
    clip: (m: 'cut' | 'copy') => clipSelection(m),
    paste: () => { paste().catch((err) => setError(errText(err))); },
    // Ctrl+F: in a folder the search stays inside it, until you take that off.
    find: () => setSeek({ folder: view.kind === 'folder' ? view.id : null, n: Date.now() }),
    // F: the pictures selected go to the favourites (all of them there already: out again).
    favourite: (held: boolean) => {
      if (!selected.size || inTrash || inFolderList() || switchingNow()) return false;
      if (!held) void setFav([...selected], ![...selected].every((id) => itemById(id)?.favourite));
      return true;
    },
    // T: the tags of what is selected (a folder: of everything inside it, like the bar's button).
    tags: () => {
      if (inTrash || inFolderList() || switchingNow() || !keyActions.current.anySelected()) return false;
      const t = mediaActions(folders.filter((f) => selFolders.has(f.id)), [...selected], null).find((a) => a.id === 'tags');
      t?.run();
      return !!t;
    },
    openFolder: () => {
      if (selected.size || selFolders.size !== 1) return false;
      const [id] = selFolders;
      if (view.kind === 'folder' && view.id === id) return false;
      openFolder(id);
      return true;
    },
    back: () => {
      if (!history.back() && view.kind === 'folder') setView(view.id == null ? { kind: 'folders' } : { kind: 'folder', id: folder?.parentId ?? null });
    },
    forward: () => void history.forward(),
    // Alt+↑: the folder this one is in (and, from the top level, the folder list).
    up: () => {
      if (view.kind !== 'folder') return;
      if (view.id == null) setView({ kind: 'folders' });
      else openFolder(folders.find((f) => f.id === view.id)?.parentId ?? folder?.parentId ?? null);
    },
    typeJump: (k: string) => typeJump(k),
    selectAll: () => selectAll(),
    selectNone: () => {
      setSelected(new Set());
      setSelFolders(new Set());
    },
    del: () => {
      const ids = [...selected];
      // Only the folder you are in (it shows as selected): Delete doesn't delete the folder around you.
      if (!ids.length && view.kind === 'folder' && selFolders.size === 1 && selFolders.has(view.id ?? -1)) return;
      if (selFolders.size && view.kind !== 'trash') {
        askDeleteMany();
        return;
      }
      if (view.kind === 'trash') setDialog({ t: 'forever', ids, folder: null, what: plural(ids.length, 'item') });
      else if (view.kind === 'lookalikes') setDialog({ t: 'deleteMany', folders: [], items: ids });
      else trashItems(ids).catch((e) => setError(errText(e)));
    },
  };

  // The mouse's back / forward buttons do what Backspace / Alt+→ do here (App, keylayers.ts).
  useEffect(() => {
    if (frozen) return;
    setScreenNav({ back: () => keyActions.current.back(), forward: () => keyActions.current.forward() });
    return () => setScreenNav(null);
  }, [frozen]);

  // ---- import ----------------------------------------------------------------------

  const currentTarget = (): number | null => (view.kind === 'folder' ? view.id : null);

  const beginImport = useCallback(async (paths: string[], target: number | null) => {
    try {
      const summary = await api.inspectDrop(paths);
      if (summary.archives.some((a) => a.needsPassword)) {
        setDialog({ t: 'archivePassword', paths, target, summary });
        return;
      }
      if (!summary.files && !summary.archives.length) {
        setError(summary.problems?.length && summary.problems[0][1] !== 'not found' ? `“${summary.problems[0][0]}” can’t be imported: ${summary.problems[0][1]}.` : summary.unsupported
          ? 'Nothing to import there: only files Windows makes by itself (like Thumbs.db or desktop.ini), or files that are gone.'
          : 'Nothing to import there.');
        return;
      }
      importAsked(await api.startImport(paths, target, null));
    } catch (e) {
      setError(errText(e));
    }
  }, []);

  useEffect(() => {
    if (covered) return; // (the screen on top has its own)
    setDropHandler((paths, target) => {
      let t: number | null = currentTarget();
      if (target === 'folder:top') t = null;
      else if (target?.startsWith('folder:')) t = Number(target.slice(7));
      beginImport(paths, t);
    });
    return () => setDropHandler(null);
  });

  useEffect(() => {
    // Progress shows in the background-jobs ring (jobs.ts); the summary card here.
    const b = onEvent<ImportReport>('import-done', (r) => {
      setReports((rs) => [...rs, r]);
      const ids = r.ids ?? [];
      if (ids.length) {
        // (The card says what came in; Ctrl+Z takes it back.)
        let taken = { items: ids, folders: r.newFolders ?? [] };
        pushUndo(`Imported ${plural(ids.length, 'item')}`, async () => { taken = await api.importUndo(ids, r.newFolders ?? []); }, async () => {
          if (taken.folders.length) await api.restoreFolders(taken.folders);
          await api.restoreItems(taken.items);
        }, beganAt(`import-${r.job}`));
      }
      kickThumbnails();
      // Once you pause, in place (calm.ts).
      reloadCalmly();
      nav.refresh().catch(() => {});
    });
    // Viewable copies of MOV, HEIC… files: new items next to their originals.
    const v = onEvent<ViewableDone>('viewable-done', (d) => {
      if (d.error) say(d.error, 'problem');
      else if (d.failed.length) say(`${plural(d.failed.length, 'viewable copy', 'viewable copies')} couldn't be made. ${d.failed[0][0]}: ${d.failed[0][1]}`, 'problem');
      if (!d.made) return;
      kickThumbnails();
      reloadCalmly();
      nav.refresh().catch(() => {});
    });
    // Converting and making an animation go on when their window is closed: what they made shows here, and how it
    // went is said here when that window isn't open to say it.
    const arrived = () => {
      kickThumbnails();
      reloadCalmly();
      nav.refresh().catch(() => {});
    };
    const c = onEvent<ConvertDone>('convert-done', (d) => {
      if (d.created.length || d.replaced) arrived();
      const made = d.made ?? [];
      let swaps = d.swaps ?? [];
      if (made.length || swaps.length) {
        pushUndo(`Converted ${plural(made.length + swaps.length, 'item')}`, () => api.convertUndo(swaps, made), async () => { swaps = await api.convertRedo(swaps, made); }, beganAt('convert'));
      }
      if (!resultShows('convert')) say(...convertText(d), showAction(d.created));
    });
    const an = onEvent<AnimationDone>('animation-done', (d) => {
      if (d.id != null) arrived();
      if (!resultShows('animation')) say(...animationText(d), showAction(d.id != null ? [d.id] : []));
    });
    // Items that arrived from the phone are in the library now: the same as an import finishing.
    const offPhone = onTransferArrived(() => {
      kickThumbnails();
      reloadCalmly();
      nav.refresh().catch(() => {});
    });
    return () => {
      for (const x of [b, v, c, an]) x.then((u) => u());
      offPhone();
    };
  }, [reload]); // eslint-disable-line react-hooks/exhaustive-deps

  /** `packed`: archives are stored as they are (one file each), not unpacked. */
  const pickAndImport = async (directory: boolean, packed = false) => {
    if (!inTauri) return;
    const r = await open({ directory, multiple: true, title: directory ? 'Import folders' : packed ? 'Import files, keeping archives packed' : 'Import files or archives (.7z, .zip)',
      filters: directory ? undefined : IMPORT_FILTERS });
    const paths = Array.isArray(r) ? r : r ? [r] : [];
    if (!paths.length) return;
    if (packed) api.startImport(paths, currentTarget(), null, true, true).then(importAsked).catch((e) => setError(errText(e)));
    else beginImport(paths, currentTarget());
  };

  // ---- derived -------------------------------------------------------------------------

  const timeline = view.kind === 'timeline';
  // A person's own page, their timeline or a search for just them: the face tools (face wall, Best faces, time-lapse).
  const facePerson = view.kind === 'folder' && folder?.person ? folder.id : view.kind === 'timeline' && view.person != null ? view.person
    : view.kind === 'search' && view.people?.length === 1 && !view.tags.length && !view.names.length && view.within == null ? view.people[0] : null;
  const facePersonName = facePerson != null ? folders.find((f) => f.id === facePerson)?.name ?? 'Person' : '';
  const [faceWallFor, setFaceWallFor] = useState<number | null>(null);
  const faceWall = facePerson != null && faceWallFor === facePerson;
  const inTrash = view.kind === 'trash';
  // Each item's grid entry is made once per item object (unchanged items keep
  // theirs, so their tiles don't draw again: MediaGrid's Tile is memoised).
  const deco = useRef(new WeakMap<Item, Item & { key: string; added: number; date: number }>());
  const sortedLast = useRef<{ by: SortBy; list: (Item & { key: string; added: number; date: number })[] } | null>(null);
  const shownFresh = useMemo(() => {
    const d = (i: Item) => {
      let x = deco.current.get(i);
      if (!x) deco.current.set(i, (x = { ...i, key: String(i.id), added: i.importedAt, date: i.takenAt }));
      return x;
    };
    if (timeline) {
      const dir = sort === 'oldest' ? 1 : -1;
      return [...items].sort((a, b) => dir * (a.takenAt - b.takenAt) || dir * (a.id - b.id)).map(d);
    }
    if (inTrash || view.kind === 'similar') return items.map(d);
    const list = sortAgain(items.map(d), sort, sortedLast.current);
    sortedLast.current = { by: sort, list };
    return list;
  }, [items, sort, timeline, inTrash, view.kind]);
  // After background work, what is on screen keeps its place (calm.ts).
  const shown = useStableList(shownFresh, (x) => x.id, bgList.current, `${viewK}|${sort}`);
  // Something to show ("Show in its folder", back from the viewer) that isn't here is given up on, so it doesn't
  // jump into view later.
  useEffect(() => {
    const r = revealHere;
    if (!r || r.n === revealedN || loadedView !== viewK) return;
    const t = setTimeout(() => setRevealedN(r.n), 5000);
    return () => clearTimeout(t);
  }, [revealHere, revealedN, loadedView, viewK, shown]); // eslint-disable-line react-hooks/exhaustive-deps
  // (For actions that finish later: what is there by then.)
  now.current = { view, shown, selected, selFolders, anchor, cursor, pickNext: GRID_VIEWS(view) && !faceWall && !frozen };
  // Headers: the timeline by month, Recently viewed by day.
  const byDay = view.kind === 'viewed' && sort === 'listed';
  const groups = useMemo(() => (timeline ? monthGroups(shown.map((i) => i.takenAt)) : byDay ? dayGroups(shown.map((i) => i.lastViewedAt ?? 0)) : undefined), [timeline, byDay, shown]);
  // Faces of the items shown, for face boxes and face-aware tiles.
  const wantFaces = faceBoxesOn || look.faceCrop;
  const faceKey = useMemo(() => (wantFaces ? shown.filter((i) => i.kind === 'image' || i.kind === 'gif').map((i) => i.id).join(',') : ''), [wantFaces, shown]);
  // Which of them were asked about. A scan moves on: those without faces are asked about again (at most twice a
  // minute, and once you pause: calm.ts). Face data deleted: all of them are.
  const askedFaces = useRef(new Set<number>());
  const facesNow = useRef(gridFaces);
  facesNow.current = gridFaces;
  const [faceTick, setFaceTick] = useState(0);
  const forgetFaces = () => {
    askedFaces.current.clear();
    setFaceTick((n) => n + 1);
  };
  useEffect(() => {
    let last = 0;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const off = onFaceProgress(() => {
      timer ??= setTimeout(() => {
        timer = null;
        last = Date.now();
        calmly('library-faces', () => {
          for (const [id, f] of facesNow.current) if (!f.length) askedFaces.current.delete(id);
          setFaceTick((n) => n + 1);
        });
      }, Math.max(0, 30_000 - (Date.now() - last)));
    });
    return () => {
      off();
      if (timer) clearTimeout(timer);
    };
  }, []);
  useEffect(() => {
    if (!faceKey) return;
    let live = true;
    const ids = faceKey.split(',').map(Number).filter((id) => !askedFaces.current.has(id));
    if (!ids.length) return;
    // In batches (the backend takes up to 2,000 at a time), so every item gets its faces.
    void (async () => {
      for (let i = 0; i < ids.length && live; i += 2000) {
        const part = ids.slice(i, i + 2000);
        const res = await api.facesOfMany(part).catch(() => null);
        if (!live || !res) return;
        part.forEach((id) => askedFaces.current.add(id));
        setGridFaces((m) => {
          const n = new Map(m);
          let changed = false;
          const put = (id: number, f: FaceBox[]) => {
            // (The same faces again: the tile keeps its object and doesn't draw again.)
            if (JSON.stringify(n.get(id)) === JSON.stringify(f)) return;
            n.set(id, f);
            changed = true;
          };
          const found = new Map(res);
          for (const id of part) put(id, found.get(id) ?? []);
          return changed ? n : m;
        });
      }
    })();
    return () => {
      live = false;
    };
  }, [faceKey, faceTick]);

  // The sidebar tree, every level sorted the same way; folder cards sorted by the Sort menu.
  // Steady (foldersort.ts): the numbers a sort uses are taken when the sort is chosen
  // (or chosen again), so background work and opening folders don't reshuffle them.
  const sideSnap = useRef<SortSnap | null>(null);
  const cardSnap = useRef<SortSnap | null>(null);
  const [resort, setResort] = useState(0);
  const tree = useSameList(useMemo(() => {
    sideSnap.current = updateSnap(sideSnap.current, `${sideSort}#${resort}`, folders, fprefs.opened);
    return sortSteady(folders, sideSnap.current, (l, o) => sortTree(l, sideSort, o));
  }, [folders, sideSort, fprefs.opened, resort]));
  const cards = useSameList(useMemo(() => {
    const list = view.kind !== 'folders' ? subfolders : !everyFolder ? folders.filter((f) => f.parentId === null) : folders;
    if (view.kind === 'folders' && everyFolder && cardSort === 'own') return folders;
    cardSnap.current = updateSnap(cardSnap.current, `${cardSort}#${resort}#${viewK}`, list, fprefs.opened);
    return sortSteady(list, cardSnap.current, (l, o) => sortFolders(l, cardSort, o));
  }, [view.kind, subfolders, folders, everyFolder, cardSort, fprefs.opened, resort, viewK]));
  const pinned = useSameList(useMemo(() => {
    const list = folders.filter((f) => f.pinned);
    if (!sideSnap.current) return sortPinned(list, sideSort, fprefs.pins, fprefs.opened);
    return sortSteady(list, sideSnap.current, (l, o) => sortPinned(l, sideSort, fprefs.pins, o));
  }, [folders, sideSort, fprefs.pins, fprefs.opened, tree])); // eslint-disable-line react-hooks/exhaustive-deps
  const selIds = [...selected];
  const allSelected = shown.length > 0 && shown.every((i) => selected.has(i.id));
  /** The look-alike groups on the page (for the question before deleting). */
  const lookGroups = useRef<Item[][]>([]);
  /** Look-alikes: what each group starts out with is marked again, also what you unmarked by hand. */
  const markAgain = () => {
    resetMarks();
    setLookTick((t) => t + 1);
  };
  /** Everything shown here: the folder cards and the items (not the folder you are in). */
  function selectAll() {
    if (view.kind === 'lookalikes') return markAgain();
    if (switchingNow()) return;
    // (A filter is about the items: the folder cards hold things it hides.)
    setSelFolders(new Set(inTrash || view.filter ? [] : cards.map((f) => f.id)));
    if (!gridView || !shown.length) return setSelected(new Set());
    setSelected(new Set(shown.map((i) => i.id)));
    setAnchor(shown[0].id);
  }
  const gridView = GRID_VIEWS(view);
  const looks = view.kind === 'lookalikes';

  /** The item the viewer was opened on, and the element it grew from (for coming back). */
  const opened = useRef<{ id: number; el: HTMLElement | null } | null>(null);
  const markOpen = (id: number | undefined, auto: boolean) => {
    opened.current = id != null && !auto ? { id, el: sourceElement(id) } : null;
    return id != null && !auto ? openRect(id) : undefined;
  };
  const playList = (all: Item[], auto: boolean, startId?: number, title = viewTitle(view, folder)) => {
    // Other files open to their info panel; music plays among the list's music; slideshows leave both out (kinds.ts).
    const start = startId != null ? all.find((i) => i.id === startId) : undefined;
    if (!auto && start && opensAsInfo(start.kind)) return setDialog({ t: 'fileInfo', item: start });
    const list = viewerList(all, start?.kind, auto);
    if (!list.length) {
      if (all.length) setNote({ text: 'Nothing to show here: music and other files don’t play in slideshows.', at: 0 });
      return;
    }
    const fromRect = markOpen(startId, auto);
    nav.go({
      name: 'viewer',
      items: list.map(fromItem),
      startKey: startId != null ? `v${startId}` : undefined,
      title,
      auto,
      back: view,
      order: timeline || view.kind === 'similar' ? 'listed' : playOrder(sort),
      fromRect,
      person: view.kind === 'folder' && folder?.person ? folder.id : view.kind === 'timeline' ? view.person
        : view.kind === 'search' && view.people?.length === 1 ? view.people[0] : null,
      // In a folder: its slideshow settings and where you stopped are remembered.
      place: view.kind === 'folder' ? { key: view.id == null ? 'top' : `f${view.id}`, name: view.id == null ? NO_FOLDER : folder?.name ?? 'this folder' } : null,
    });
  };
  // Closing the viewer: bring the item's tile into view (instantly, still under
  // the viewer) and select it, and say where it is so the picture can shrink into it.
  const closeReveal = useRef<(id: number) => ReturnType<typeof visibleRect>>(() => null);
  closeReveal.current = (id) => {
    const o = opened.current;
    let rect = gridView ? revealInGrid(id) : null;
    if (!rect) {
      // Not in the media grid (People page, look-alikes…): the tile it was opened from, if it is that item.
      const el = o?.id === id && o.el?.isConnected ? o.el : sourceElement(id);
      el?.scrollIntoView({ block: 'nearest' });
      rect = visibleRect(el ?? null);
    }
    if (gridView && shown.some((i) => i.id === id)) {
      const p = returnPick(selected, o?.id ?? null, id);
      if (p) {
        setSelected(p.selected);
        setAnchor(p.anchor);
        setCursor(p.cursor);
        setSelFolders(new Set());
      }
    }
    return rect;
  };
  useEffect(() => {
    setLibraryReveal((id) => closeReveal.current(id));
    return () => setLibraryReveal(null);
  }, []);
  // While frozen: grid videos are paused where they are, folder cards stop cycling.
  // Grid and card previews rest through previewgate.ts; any other video here is paused too.
  const coverKey = useId();
  useEffect(() => {
    setPreviewCover(coverKey, frozen);
    return () => setPreviewCover(coverKey, false);
  }, [frozen, coverKey]);
  useEffect(() => {
    const el = root.current;
    if (!frozen || !el) return;
    setHoveredCard(null);
    const paused = [...el.querySelectorAll('video')].filter((v) => !v.paused && !v.dataset.gated);
    paused.forEach((v) => v.pause());
    return () => paused.forEach((v) => { if (v.isConnected) v.play().catch(() => {}); });
  }, [frozen]);

  const playItems = (auto: boolean, startId?: number, onlySelected = false) => {
    const list = onlySelected && selected.size > 1 ? shown.filter((i) => selected.has(i.id)) : shown;
    playList(list, auto, startId);
  };

  /**
   * Open an item with its own folder as the playlist. `stay`: going back returns
   * to this view as it was (the People page); otherwise to the item's folder.
   */
  const openInFolder = async (it: Item, stay = false, another?: () => void) => {
    try {
      if (opensAsInfo(it.kind)) return setDialog({ t: 'fileInfo', item: it });
      const fromRect = stay ? markOpen(it.id, false) : undefined;
      const list = viewerList(await api.queryItems({ folder: it.folderId }), it.kind, false);
      const name = it.folderId == null ? NO_FOLDER : folders.find((f) => f.id === it.folderId)?.name ?? 'Folder';
      nav.go({ name: 'viewer', items: list.map(fromItem), startKey: `v${it.id}`, title: name, auto: false, back: stay ? view : { kind: 'folder', id: it.folderId }, fromRect, another });
    } catch (e) {
      setError(errText(e));
    }
  };
  const randomJourney = async () => {
    try {
      const p = await api.randomJourney();
      if (!p) return setError('Nothing to visit yet: import some pictures or videos first (folders left out of this don’t count).');
      openInFolder({ id: p.item, folderId: p.folder } as Item, false, () => void randomJourney());
    } catch (e) {
      setError(errText(e));
    }
  };

  const openFolder = (id: number | null) => setView({ kind: 'folder', id });
  /** The "›" in the folder path: the folders at that level, to jump sideways. */
  const crumbJump = (e: React.MouseEvent, parent: number | null) => {
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    const kids = folders.filter((f) => f.parentId === parent);
    setCtx({ x: r.left, y: r.bottom + 4, title: parent == null ? 'Main folders' : folders.find((f) => f.id === parent)?.name ?? 'Folders',
      items: kids.length ? kids.map((f) => ({ label: f.name, checked: view.kind === 'folder' && view.id === f.id, hint: f.items ? count(f.items) : undefined, onSelect: () => openFolder(f.id) }))
        : [{ label: 'No folders here', disabled: true, onSelect: () => {} }] });
  };
  /** Open an item's folder with the item highlighted. */
  const showInFolder = (it: Item) => {
    setView({ kind: 'folder', id: it.folderId });
    showItem(it.id);
  };
  /** From the river's and the museum's viewer: everything of this person, here or in a new tab. */
  const everythingOf = (person: number) => setView({ kind: 'search', tags: [], names: [], people: [person] });
  const openPersonTab = (person: number) => tabs?.open({ kind: 'search', tags: [], names: [], people: [person] });
  /** Shift + middle-click a folder: play it as a slideshow. */
  const playFolder = async (f: FolderCard) => {
    const list = await api.queryItems({ folder: f.id, recursive: true });
    if (list.length) nav.go({ name: 'viewer', items: list.map(fromItem), title: f.name, auto: true, back: view, person: f.person ? f.id : null, place: { key: `f${f.id}`, name: f.name } });
    else setNote({ text: `“${f.name}” is empty`, at: 0 });
  };
  const folderMiddle = (e: React.MouseEvent, f: FolderCard) => {
    e.preventDefault();
    // Middle-click opens it in a new tab; Shift + middle-click plays it.
    if (e.shiftKey || !tabs) void playFolder(f);
    else tabs.open({ kind: 'folder', id: f.id });
  };
  // Type to jump: the first folder card or item whose name starts with what you type.
  const jumpBuf = useRef({ text: '', at: 0 });
  // Typing a letter in the folder list (left side) jumps to the next folder whose name starts
  // with it, like Explorer: E → "Easy", E again → "Emine", then "Ezgi"; F → "Felek". Letters typed
  // quickly one after another spell the start of a name ("em" → "Emine"). Folded folders are
  // skipped. In the right-hand side (the folder's contents) letters do nothing.
  const sideZone = useRef(false);
  /** Is the folder list what you are using (letters typed there jump to a folder)? */
  const inFolderList = () => {
    const focus = document.activeElement;
    return !focus?.closest('.lib-main') && (sideZone.current || !!focus?.closest('.side-col'));
  };
  const typeJump = (k: string) => {
    if (!inFolderList()) return;
    const now = Date.now();
    const b = jumpBuf.current;
    const fresh = now - b.at > 900;
    b.at = now;
    // The same letter again cycles; a different one quickly after spells a longer start.
    b.text = fresh || b.text === k || (b.text.length === 1 && foldName(b.text) === foldName(k)) ? k : b.text + k;
    const q = foldName(b.text);
    const rows = [...document.querySelectorAll<HTMLElement>('.side-col .side-row.tree[data-order], .side-col .rail-folder[data-order]')];
    if (!rows.length) return;
    const nameOf = (el: HTMLElement) => folders.find((f) => f.id === Number(el.dataset.order))?.name ?? '';
    const focused = document.activeElement?.closest<HTMLElement>('[data-order]');
    const at = focused ? rows.indexOf(focused) : -1;
    // A single letter starts after the folder you're on; a longer start may match that folder itself.
    const from = q.length === 1 ? at + 1 : Math.max(0, at);
    const order = [...rows.slice(from), ...rows.slice(0, from)];
    let hit = order.find((el) => foldName(nameOf(el)).startsWith(q));
    if (!hit && q.length > 1) {
      // No name starts like that: the new letter on its own (E then F quickly → "Felek").
      b.text = k;
      const one = foldName(k);
      const next = [...rows.slice(at + 1), ...rows.slice(0, at + 1)];
      hit = next.find((el) => foldName(nameOf(el)).startsWith(one));
    }
    if (!hit) return;
    const btn = hit.matches('button') ? hit : hit.querySelector<HTMLElement>('.tree-name');
    btn?.focus({ preventScroll: true });
    hit.scrollIntoView({ block: 'nearest' });
    const id = Number(hit.dataset.order);
    setSelected(new Set());
    setSelFolders(new Set([id]));
    setFolderAnchor(id);
  };
  /** What "Prepare 3D data" says it did. */
  const prepNote = (r: 'started' | 'queued' | 'already', what: string, faces = false, inUse = false) => {
    const pics = faces ? `the pictures with faces in ${what}` : `the pictures in ${what}`;
    const models = inUse ? 'for the models in use' : 'for every installed model';
    setNote({ text: r === 'already' ? `Already preparing ${pics}.` : r === 'queued' ? `${pics[0].toUpperCase()}${pics.slice(1)} will be prepared for 3D (${models}) after the job running now.` : `Preparing ${pics} for 3D in the background, ${models}${faces ? '; pictures not scanned for faces yet are left out' : ''}. See the ring in the title bar.`, at: 0 });
    // Once it is counted: how much there is and how long it takes (or that there is nothing to do).
    if (r === 'started') void whenPlanned().then((plan) => {
      if (plan) setNote({ text: /maps?,/.test(plan) ? `Preparing ${pics} for 3D in the background, ${models}: ${plan}. See the ring in the title bar.` : plan, at: 0 });
    });
  };
  const folderMenuRef = useRef<(f: FolderCard) => MenuItem[]>(() => []);
  /** A submenu row (clicking it only opens the submenu). */
  const group = (label: string, sub: (MenuItem | false | null | undefined)[], more: Partial<MenuItem> = {}): MenuItem =>
    ({ label, subOnly: true, onSelect: () => {}, sub: sub.filter((x): x is MenuItem => !!x), ...more });
  // About 15 rows, the rest in submenus (Play, Appearance, Faces, 3D, Share and export).
  const folderMenu = (f: FolderCard): MenuItem[] => [
    { label: 'Open', onSelect: () => openFolder(f.id) },
    { label: 'Search in here…', hint: 'subfolders too', onSelect: () => setSeek({ folder: f.id, n: Date.now() }) },
    ...(tabs ? [{ label: 'Open in new tab', hint: 'middle-click', onSelect: () => tabs.open({ kind: 'folder', id: f.id }) }] : []),
    group('Play', [
      { label: 'Slideshow', hint: 'Shift + middle-click', onSelect: async () => {
        const list = onlyShown(await api.queryItems({ folder: f.id, recursive: true }));
        if (list.length) nav.go({ name: 'viewer', items: list.map(fromItem), title: f.name, auto: true, back: view, person: f.person ? f.id : null, place: { key: `f${f.id}`, name: f.name } });
      } },
      { label: 'Walk through as a museum', hint: '3D', onSelect: () => openFolderMuseum(f, (text) => setNote({ text, at: 0 })) },
      { label: 'Discovery river from here', hint: 'drift through it', onSelect: () => openFolderRiver(f, (text) => setNote({ text, at: 0 })) },
      { label: 'Speed round', hint: 'favourite fast', sepBefore: true, onSelect: () => startSpeedRound(f) },
      { label: 'Duel', hint: 'pick the one you like more', onSelect: () => startDuel(f) },
      { label: 'Slot machine', hint: 'feeling lucky?', onSelect: () => setDialog({ t: 'slots', folder: f }) },
      { label: 'Quick sort', hint: 'send items to folders fast', sepBefore: true, onSelect: () => setDialog({ t: 'quickSort', folder: f }) },
    ]),
    { label: 'Cut', hint: 'Ctrl+X', sepBefore: true, onSelect: () => clipThese('cut', [f.id], []) },
    { label: 'Copy', hint: 'Ctrl+C', onSelect: () => clipThese('copy', [f.id], []) },
    ...(clipboard || inTauri ? [{ label: 'Paste here', hint: 'Ctrl+V', onSelect: () => { paste(f.id).catch((err) => setError(errText(err))); } }] : []),
    { label: f.pinned ? 'Unpin from the top' : 'Pin to the top', sepBefore: true, onSelect: () => setPinned(f, !f.pinned) },
    group('Appearance', [
      { label: 'Colour and emoji…', onSelect: () => setDialog({ t: 'look', folder: f }) },
      { label: 'Choose cover…', onSelect: () => setDialog({ t: 'cover', folder: f }) },
      f.cover != null && { label: 'Adjust cover…', hint: 'drag and zoom', onSelect: () => setDialog({ t: 'coverFrame', folder: f.id }) },
      { label: bannerOf(f.id) ? 'Change banner…' : 'Set banner…', hint: 'wide, at the top', onSelect: () => setDialog({ t: 'banner', folder: f }) },
      !!bannerOf(f.id) && { label: 'Remove banner', onSelect: () => removeBanner(f) },
    ]),
    { label: 'Tags…', onSelect: () => setDialog({ t: 'folderTag', folder: f }) },
    { label: 'Note…', hint: f.note ? 'has a note' : undefined, onSelect: () => setDialog({ t: 'note', folder: true, id: f.id, name: f.name, note: f.note }) },
    group('Faces', [
      { label: 'Person folder', hint: 'face recognition', checked: f.person, onSelect: () => setPersonFolder(f, !f.person) },
      ...(!facesOff.has(f.id) && f.path.some((c) => facesOff.has(c.id))
        ? [
            { label: 'Scan for faces', hint: 'this once', onSelect: () => scanFaces({ folder: f.id }, `“${f.name}”`) },
            { label: 'Face search is off here', hint: `set on “${f.path.find((c) => facesOff.has(c.id))!.name}”`, disabled: true, onSelect: () => {} },
          ]
        : facesOff.has(f.id)
        ? [{ label: 'Enable face search for this folder', hint: 'subfolders too', onSelect: () => setFaceSearch(f, false) }]
        : [
            { label: 'Scan for faces', onSelect: () => scanFaces({ folder: f.id }, `“${f.name}”`) },
            { label: 'Disable face search for this folder', hint: 'subfolders too', onSelect: () => setFaceSearch(f, true) },
          ]),
      { label: 'Sort into person folders…', hint: 'recognised people', sepBefore: true, onSelect: () => openSortAll(true, { folder: f.id, label: `“${f.name}”` }) },
      { label: 'Separate pictures without faces…', hint: 'move them to a folder', onSelect: () => setDialog({ t: 'separate', folder: { id: f.id, name: f.name } }) },
      f.person && { label: 'Person timeline', hint: 'by date', onSelect: () => setView({ kind: 'timeline', person: f.id }) },
      f.person && { label: 'Face time-lapse', hint: 'faces lined up, fast', onSelect: () => openFaceTool('timelapse', f.id, f.name) },
      { label: 'Find look-alikes in here', onSelect: () => setView({ kind: 'lookalikes', folder: f.id }) },
      { label: 'Delete face data…', hint: 'faces found in here', danger: true, sepBefore: true, onSelect: () => setDialog({ t: 'delFaces', folder: f }) },
    ]),
    group('3D data', [
      // "Models in use": only the depth and outline models chosen in the 3D settings (quicker, less space).
      { label: 'Prepare 3D data, models in use', hint: 'the ones chosen in 3D settings', onSelect: () => prepNote(prepareFolder({ id: f.id, name: f.name, person: f.person }, false, true), `“${f.name}”`, false, true) },
      { label: 'Prepare 3D data, every installed model…', hint: 'takes longer, asks first', onSelect: () => setDialog({ t: 'prepAll', request: { what: `“${f.name}”`, filters: folderFilters([f], true) } }) },
      { label: 'Pictures with faces only, models in use', hint: 'scanned ones', sepBefore: true, onSelect: () => prepNote(prepareFolder({ id: f.id, name: f.name, person: f.person }, true, true), `“${f.name}”`, true, true) },
      { label: 'Pictures with faces only, every installed model…', hint: 'scanned ones, asks first', onSelect: () => setDialog({ t: 'prepAll', request: { what: `“${f.name}”`, filters: folderFilters([f], true), onlyFaces: true } }) },
      { label: 'Prepare 3D for videos and GIFs…', hint: 'once, then they play in 3D', sepBefore: true,
        onSelect: () => { mediaOf([f], []).then((list) => setDialog({ t: 'prep3d', what: `“${f.name}”`, items: moving3d(list) })).catch((err) => setError(errText(err))); } },
      { label: 'Delete 3D data…', hint: 'choose which', danger: true, sepBefore: true, onSelect: () => setDialog({ t: 'del3d', what: `“${f.name}”`, folders: [{ id: f.id, name: f.name, person: f.person }], ids: [] }) },
    ]),
    (() => {
      const at = previewsOffAt(f);
      return at === f
        ? { label: 'Make preview clips here again', hint: 'subfolders too', onSelect: () => setPreviewClips([f], false) }
        : at
          ? { label: 'Preview clips are off here', hint: `set on “${at.name}”`, disabled: true, onSelect: () => {} }
          : { label: "Don't make preview clips here", hint: 'subfolders too', onSelect: () => setPreviewClips([f], true) };
    })(),
    { label: 'Delete preview clips here…', hint: 'subfolders too', onSelect: () => setDialog({ t: 'delPreviews', folders: [f] }) },
    f.leftOut != null && f.leftOut !== f.id
      ? { label: LEAVE_OUT, hint: `set on “${folderNames.get(f.leftOut) ?? 'the folder around it'}”`, checked: true, disabled: true, onSelect: () => {} }
      : { label: LEAVE_OUT, hint: 'subfolders too', checked: f.leftOut === f.id, onSelect: () => setLeftOut([f], f.leftOut !== f.id) },
    // What the bottom bar can do with a selected folder, here too (mediaActions).
    group('Everything inside', menuOf(mediaActions([f], [], null).filter((x) => ['fav', 'tags', 'weight', 'convert', 'gif'].includes(x.id))).map((x) => ({ ...x, label: x.label.replace(' (everything inside)', '') })),
      { hint: 'favourite, tags…' }),
    group('Share and export', [
      { label: 'Share as encrypted .7z…', onSelect: () => setDialog({ t: 'share', ids: [], folders: [f.id], what: `“${f.name}”` }) },
      { label: 'Export decrypted…', onSelect: () => setDialog({ t: 'export', request: { folder: f.id }, what: `“${f.name}”` }) },
      phone.paired && { label: 'Send to phone', hint: sendHint(phone), onSelect: () => void sendToPhone([], [f.id]) },
    ]),
    { label: 'New folder inside…', sepBefore: true, onSelect: () => setDialog({ t: 'newFolder', parent: f.id }) },
    { label: 'Rename…', hint: 'F2', onSelect: () => renameFolderAsk(f) },
    { label: 'Move to…', onSelect: () => setDialog({ t: 'moveFolder', folder: f }),
      sub: moveSub((to) => { moveFolder(f, to.id).catch((err) => setError(errText(err))); }, [f.id, ...(f.parentId != null ? [f.parentId] : [])], [], () => setDialog({ t: 'moveFolder', folder: f })) },
    { label: 'Extract here', hint: 'contents move up', onSelect: () => extractHere(f) },
    { label: 'Move to trash…', hint: 'Delete', danger: true, sepBefore: true, onSelect: () => askFolderTrash({ t: 'deleteFolder', folder: f }) },
  ];
  folderMenuRef.current = folderMenu;

  const setPersonFolder = (f: FolderCard, on: boolean) => act(async () => {
    await api.setPersonFolder(f.id, on);
    did(on ? `“${f.name}” is now a person folder` : `“${f.name}” is no longer a person folder`, () => api.setPersonFolder(f.id, !on), () => api.setPersonFolder(f.id, on));
    if (on) {
      await askFaceScan({ folder: f.id }, `“${f.name}”`);
    }
  });
  /** The folder (itself or one it is inside) where preview clips were turned off, if any. */
  const previewsOffAt = (f: FolderCard): FolderCard | null => {
    if (previewsOff.has(f.id)) return f;
    const up = [...f.path].reverse().find((c) => previewsOff.has(c.id));
    return up ? folders.find((x) => x.id === up.id) ?? null : null;
  };
  /** "Don't make preview clips here" / "Make preview clips here again" (subfolders too), undoable. */
  const setPreviewClips = (fs: FolderCard[], off: boolean) => act(async () => {
    const ids = fs.map((f) => f.id);
    const change = async (to: boolean) => {
      await api.previewsFolderOff(ids, to);
      setPreviewsOff((cur) => {
        const next = new Set(cur);
        for (const id of ids) {
          if (to) next.add(id);
          else next.delete(id);
        }
        return next;
      });
    };
    await change(off);
    const what = fs.length === 1 ? `“${fs[0].name}”` : plural(fs.length, 'folder');
    did(off ? `No preview clips are made in ${what} (subfolders too)` : `Preview clips are made in ${what} again`, () => change(!off), () => change(off));
  });
  /** These folders never come up by themselves (the river, Today's pick, Memories, Random journey), or do again (leftout.rs). */
  const setLeftOut = (fs: FolderCard[], out: boolean) => act(async () => {
    // (Only those it changes, so undoing it leaves the others as they were.)
    const todo = fs.filter((f) => (f.leftOut === f.id) !== out);
    if (!todo.length) return;
    const ids = todo.map((f) => f.id);
    await api.leaveOutFolders(ids, out);
    const what = todo.length === 1 ? `“${todo[0].name}”` : plural(todo.length, 'folder');
    did(out ? `Left ${what} out of the river, picks and memories` : `${what} can come up by ${todo.length === 1 ? 'itself' : 'themselves'} again`,
      () => api.leaveOutFolders(ids, !out), () => api.leaveOutFolders(ids, out));
  }, { around: true });
  /** "Take off this list" in Recently viewed. */
  const unview = (ids: number[]) => act(async () => {
    const putBack = takeAway(ids);
    let was = await api.forgetViewed(ids, false).catch((e) => {
      putBack();
      throw e;
    });
    did(`Took ${plural(ids.length, 'item')} off Recently viewed`, () => api.restoreViewed(was), async () => { was = await api.forgetViewed(ids, false); });
  }, { around: true });
  const clearViewed = async (everything: boolean) => {
    let was: Viewed[] = [];
    let searches: (() => Promise<void>) | null = null;
    const forget = async () => {
      was = await api.forgetViewed(null, everything);
      searches = everything ? await forgetSearches() : null;
    };
    await forget();
    did(everything ? 'Forgot what was viewed and searched' : 'Cleared Recently viewed', async () => {
      await api.restoreViewed(was);
      await searches?.();
    }, forget);
    await reload({ quiet: true });
  };
  const [previewsAlsoOff, setPreviewsAlsoOff] = useState(true);
  const deletePreviewClips = async (fs: FolderCard[], alsoOff: boolean) => {
    try {
      if (alsoOff) {
        await api.previewsFolderOff(fs.map((f) => f.id), true);
        setPreviewsOff((cur) => new Set([...cur, ...fs.map((f) => f.id)]));
      }
      const n = await api.previewsDeleteFolders(fs.map((f) => f.id));
      const where = fs.length === 1 ? `“${fs[0].name}”` : plural(fs.length, 'folder');
      setNote({ text: n ? `Deleted the preview clips of ${plural(n, 'video')} in ${where}${alsoOff ? '; no new ones are made there' : ''}.` : `There were no preview clips in ${where}.`, at: 0 });
      void reload({ quiet: true });
    } catch (e) {
      setError(errText(e));
    }
  };
  const setFaceSearch = (f: FolderCard, off: boolean) => act(async () => {
    const change = async (to: boolean) => {
      const left = await api.facesFolderOff(f.id, to);
      setFacesOff((cur) => {
        const next = new Set(cur);
        if (to) next.add(f.id);
        else next.delete(f.id);
        return next;
      });
      return left;
    };
    const n = await change(off);
    if (!off) kickFaceScanner();
    const label = off
      ? `Face search is off for “${f.name}”${n ? ` (${plural(n, 'item')} left the scan queue)` : ''}`
      : `Face search is on again for “${f.name}”${n ? ` · scanning ${plural(n, 'item')}` : ''}`;
    did(label, () => change(!off), () => change(off));
  });
  /** Undo of making a folder. One that has something in it by now stays (undoing must never put your things in the trash). */
  const removeNewFolder = async (id: number) => {
    const f = (await api.folders()).find((x) => x.id === id);
    if (!f) return;
    if (f.items || f.subfolders) throw new Error(`“${f.name}” has something in it by now, so it stays`);
    await api.deleteFolder(id);
  };
  /** A new folder: selected and scrolled to (it can be anywhere in a long list), and Ctrl+Z takes it away again. */
  const newFolder = async (parent: number | null, name: string) => {
    const at = viewKRef.current;
    const id = await api.createFolder(parent, name);
    did(`Made the folder “${name}”`, () => removeNewFolder(id), () => api.restoreFolder(id));
    await reload({ quiet: true });
    if (viewKRef.current !== at) return;
    setSelected(new Set());
    setSelFolders(new Set([id]));
    setFolderAnchor(id);
    setTimeout(() => {
      const card = scroller.current?.querySelector<HTMLElement>(`[data-card="${id}"]`);
      (card ?? side.current?.querySelector<HTMLElement>(`[data-order="${id}"]`))?.scrollIntoView({ block: 'nearest' });
    }, 60);
  };
  /** A folder made in the Move window: nothing here jumps to it (the window itself chooses it). */
  const folderForMove = async (parent: number | null, name: string): Promise<number> => {
    const id = await api.createFolder(parent, name);
    did(`Made the folder “${name}”`, () => removeNewFolder(id), () => api.restoreFolder(id));
    await reload({ quiet: true, around: true });
    return id;
  };
  /** What every "Move to…" window gets: your last folders (not the ones these things are in), and a way to make one. */
  const pickerExtras = (notIn: (number | null)[] = []) => ({
    recent: moveRecent.current.filter((id) => !notIn.includes(id)).slice(0, 5),
    onCreate: folderForMove,
  });
  const deleteFaceData = async (f: FolderCard) => {
    try {
      const n = await api.facesDeleteFolder(f.id);
      noteFaceProgress();
      forgetFaces();
      setNote({ text: n ? `Deleted ${plural(n, 'face')} found in “${f.name}”` : `No faces had been found in “${f.name}”`, at: 0 });
    } catch (e) {
      setError(errText(e));
    }
  };
  const deleteItemFaces = async (ids: number[], what: string) => {
    try {
      const n = await api.facesDeleteItems(ids);
      noteFaceProgress();
      forgetFaces();
      setNote({ text: n ? `Deleted ${plural(n, 'face')} found in ${what}` : `No faces had been found in ${what}`, at: 0 });
    } catch (e) {
      setError(errText(e));
    }
  };
  const scanFaces = async (req: { ids?: number[]; folder?: number }, what: string) => {
    try {
      await askFaceScan(req, what);
    } catch (e) {
      setError(errText(e));
    }
  };

  // ---- one selection of folders and items ----------------------------------------------

  /** Move folders and items to the same place, undone together. */
  const moveMixed = async (fs: FolderCard[], ids: number[], target: number | null) => {
    const at = viewKRef.current;
    const todo = fs.filter((f) => f.parentId !== target);
    const before = await homesOf(ids);
    let moved: FolderCard[] = [];
    let items = 0;
    try {
      const mv = await api.moveFolders(todo.map((f) => [f.id, target]));
      moved = mv.error ? todo.slice(0, mv.done) : todo;
      if (mv.error) throw new Error(mv.error);
      if (ids.length) {
        await api.moveItems(ids, target);
        items = ids.length;
      }
      bumpMoveStat(target);
    } finally {
      // What did move can be undone, also when the rest failed.
      if (moved.length || items) {
        const what = [moved.length ? plural(moved.length, 'folder') : '', items ? plural(items, 'item') : ''].filter(Boolean).join(' and ');
        did(`Moved ${what} ${toFolder(target === null ? null : nameOfFolder(target), moved.length + items)}`, async () => {
          const said = items ? await moveHome(before, moved.length > 0) : undefined;
          const back = await api.moveFolders(moved.map((f) => [f.id, f.parentId]));
          if (back.error) throw new Error(back.error);
          return said;
        }, async () => {
          const again = await api.moveFolders(moved.map((f) => [f.id, target]));
          if (again.error) throw new Error(again.error);
          if (items) await api.moveItems(ids, target);
        });
      }
      if (viewKRef.current === at) {
        setSelFolders(new Set());
        setSelected(new Set());
      }
      await reload({ quiet: true });
    }
  };

  /** F2: rename what is selected (folders in tree order, then items as shown). */
  const askRename = () => {
    if (inTrash || looks) return;
    const fs = folders.filter((f) => selFolders.has(f.id));
    const its = [...shown.filter((i) => selected.has(i.id)), ...[...selected].filter((id) => !shown.some((i) => i.id === id)).map(itemById).filter((i): i is Item => !!i)];
    const entries: RenameEntry[] = [
      ...fs.map((f): RenameEntry => ({ kind: 'folder', id: f.id, name: f.name })),
      ...its.map((i): RenameEntry => ({ kind: 'item', id: i.id, name: i.name, ext: i.ext })),
    ];
    if (entries.length) setDialog({ t: 'renameMany', entries });
  };
  const renameFolderAsk = (f: FolderCard) => setDialog({ t: 'renameMany', entries: [{ kind: 'folder', id: f.id, name: f.name }] });
  const doRename = async (changes: { entry: RenameEntry; name: string }[]) => {
    const pick = (k: 'folder' | 'item', fromNew: boolean) =>
      changes.filter((c) => c.entry.kind === k).map((c): [number, string] => [c.entry.id, fromNew ? c.name : c.entry.name]);
    await api.renameMany(pick('folder', true), pick('item', true));
    did(changes.length === 1 ? `Renamed “${changes[0].entry.name}” to “${changes[0].name}”` : `Renamed ${plural(changes.length, 'thing')}`,
      () => api.renameMany(pick('folder', false), pick('item', false)), () => api.renameMany(pick('folder', true), pick('item', true)));
    await wordsChanged(changes.filter((c) => c.entry.kind === 'item').map((c) => c.entry.id));
    nav.refresh().catch(() => {});
  };

  // ---- rubber-band selection: drag a box in empty space -------------------------------------
  /** The grid's own hit test (tiles scrolled out of the drawn range count too). */
  const gridHit = useRef<((r: { left: number; top: number; right: number; bottom: number }) => number[]) | null>(null);
  const rubberBand = (e: React.PointerEvent) => {
    if (e.button !== 0) return;
    const t = e.target as HTMLElement;
    if (t.closest('button, a, input, select, textarea, [data-item], [data-card], .dropzone, .looks, .memories, .menu, [role=dialog]')) return;
    const sc = scroller.current;
    if (!sc) return;
    // Not on the scrollbar.
    const sr = sc.getBoundingClientRect();
    if (e.clientX > sr.left + sc.clientWidth) return;
    const additive = e.ctrlKey || e.metaKey || e.shiftKey;
    const startSel = new Set(additive ? selected : []);
    const startFolders = new Set(additive ? [...selFolders].filter((id) => id !== openHere) : []);
    const x0 = e.clientX;
    const y0 = e.clientY + sc.scrollTop;
    let box: HTMLDivElement | null = null;
    let last: PointerEvent | null = null;
    let edge = 0;
    const move = (ev: PointerEvent) => {
      const y1 = ev.clientY + sc.scrollTop;
      if (!box && Math.hypot(ev.clientX - x0, y1 - y0) < 6) return;
      if (!box) {
        box = document.createElement('div');
        box.className = 'rubber';
        document.body.appendChild(box);
      }
      const top = Math.min(y0, y1) - sc.scrollTop;
      const r = { left: Math.min(x0, ev.clientX), top, right: Math.max(x0, ev.clientX), bottom: top + Math.abs(y1 - y0) };
      Object.assign(box.style, { left: `${r.left}px`, top: `${r.top}px`, width: `${r.right - r.left}px`, height: `${r.bottom - r.top}px` });
      // Scroll when the box reaches the edge (and keep scrolling while it stays there).
      last = ev;
      if (ev.clientY > sr.bottom - 30) sc.scrollTop += 20;
      else if (ev.clientY < sr.top + 30) sc.scrollTop -= 20;
      if (!edge && (ev.clientY > sr.bottom - 30 || ev.clientY < sr.top + 30)) {
        edge = window.setInterval(() => {
          if (!last || (last.clientY <= sr.bottom - 30 && last.clientY >= sr.top + 30)) {
            window.clearInterval(edge);
            edge = 0;
            return;
          }
          move(last);
        }, 50);
      }
      const hit = (el: Element) => {
        const b = el.getBoundingClientRect();
        return b.right > r.left && b.left < r.right && b.bottom > r.top && b.top < r.bottom;
      };
      const its = gridHit.current ? gridHit.current(r) : [...sc.querySelectorAll<HTMLElement>('[data-item]')].filter(hit).map((el) => Number(el.dataset.item));
      const fs = [...sc.querySelectorAll<HTMLElement>('[data-card]')].filter(hit).map((el) => Number(el.dataset.card));
      setSelected(bandPick(startSel, its, true));
      setSelFolders(bandPick(startFolders, fs, true));
    };
    const up = () => {
      window.removeEventListener('pointermove', move);
      window.removeEventListener('pointerup', up);
      if (edge) window.clearInterval(edge);
      box?.remove();
      if (!box && !additive) {
        // A plain click on empty space clears the selection.
        setSelected(new Set());
        setSelFolders(view.kind === 'folder' && view.id != null ? new Set([view.id]) : new Set());
      }
    };
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', up);
  };

  // ---- cut, copy, paste, free copies, merging, notes -------------------------------------

  /** Ctrl+X / Ctrl+C: remember what is selected; Ctrl+C also offers it to Windows (desktop, Explorer). */
  const clipSelection = (mode: 'cut' | 'copy') => clipThese(mode, topMost(selFolders).map((f) => f.id), [...selected]);
  const clipThese = (mode: 'cut' | 'copy', fs: number[], ids: number[]) => {
    if (inTrash || looks) return;
    if (!fs.length && !ids.length) return;
    const bytes = ids.reduce((n, id) => n + (itemIndex.get(id)?.size ?? 0), 0);
    setClipboard({ mode, ids, folders: fs, bytes });
    if (inTauri) noteClip();
    const what = [fs.length ? plural(fs.length, 'folder') : '', ids.length ? plural(ids.length, 'item') : ''].filter(Boolean).join(' and ');
    setNote({ text: mode === 'cut' ? `Cut ${what}: right-click a folder and choose Paste here (or open it and press Ctrl+V)` : `Copied ${what}: Paste here (right-click a folder) or Ctrl+V puts copies in another folder, or on the desktop`, at: 0 });
    if (mode === 'copy' && inTauri) copyOut(ids, fs).catch(() => {});
  };
  /** Where Ctrl+V puts things: a selected folder card / sidebar folder, else the folder you're in. */
  const pasteTarget = (): number | null | undefined => {
    if (selFolders.size === 1 && !selected.size) {
      const [id] = selFolders;
      return id;
    }
    if (view.kind === 'folder') return view.id;
    if (view.kind === 'folders') return null;
    return undefined;
  };
  const paste = async (into?: number | null) => {
    const t = into !== undefined ? into : pasteTarget();
    // Files or a picture copied outside the app are imported, unless something was cut or copied here after that.
    if (inTauri) {
      const p = await readOutside();
      if (p) {
        const to = t === undefined ? null : t;
        if (p.files.length) await beginImport(p.files, to);
        else if (p.picture) {
          const id = await savePastedPicture(to, p.picture);
          did('Pasted a picture', () => api.deleteItems([id]), () => api.restoreItems([id]));
          kickThumbnails();
          await reload({ quiet: true });
        }
        return;
      }
    }
    if (!clipboard) {
      if (inTauri) setNote({ text: 'Nothing new to paste.', at: 0 });
      return;
    }
    if (t === undefined) {
      setNote({ text: 'Open a folder to paste into.', at: 0 });
      return;
    }
    const fs = folders.filter((f) => clipboard.folders.includes(f.id));
    if (clipboard.mode === 'cut') {
      if (t != null && fs.some((f) => f.id === t || folders.find((x) => x.id === t)?.path.some((c) => c.id === f.id))) {
        setError("A folder can't be moved into itself.");
        return;
      }
      await moveMixed(fs, clipboard.ids, t);
      setClipboard(null);
      return;
    }
    // A lot to copy: copies that take no space may be what is wanted. (Not while another copy runs: Stop would stop that one.)
    let noSpace = false;
    const offer = !clipboard.folders.length && clipboard.bytes >= BIG_COPY && !jobList().some((j) => j.id === 'copy' && !j.endedAt)
      ? say(`Copying ${plural(clipboard.ids.length, 'item')} (${formatBytes(clipboard.bytes)})…`, 'note', {
        label: 'Make copies that take no space instead',
        run: () => {
          noSpace = true;
          api.cancelTask('copy').catch(() => {});
        },
      }) : null;
    if (offer == null) setNote({ text: 'Copying…', at: 0 });
    const began = Date.now();
    const r = await api.copyInto(clipboard.ids, clipboard.folders, t).catch((e) => {
      setNote(null);
      throw e;
    }).finally(() => { if (offer != null) dismiss(offer); });
    if (noSpace && !r.error) {
      // (The big copies made until then were made just now and nothing else knows them.)
      if (r.items.length) {
        await api.deleteItems(r.items);
        await api.deleteForever(r.items);
      }
      await freeCopyTo(clipboard.ids, t);
      return;
    }
    // Stopped part way: what was copied stays and can be undone.
    if (r.error) setError(`The copy stopped: ${r.error}`);
    const what = [r.folders.length ? plural(r.folders.length, 'folder') : '', r.items.length ? plural(r.items.length, 'item') : ''].filter(Boolean).join(' and ');
    if (!what) {
      setNote({ text: 'Nothing was copied.', at: 0 });
      return;
    }
    did(`Copied ${what}${r.cancelled ? ', then stopped' : ''}`, async () => {
      if (r.items.length) await api.deleteItems(r.items);
      await api.deleteFolders(r.folders);
    }, async () => {
      await api.restoreFolders(r.folders);
      if (r.items.length) await api.restoreItems(r.items);
    }, began);
    kickThumbnails();
    await reload({ quiet: true });
    nav.refresh().catch(() => {});
  };
  const freeCopyTo = async (ids: number[], target: number | null) => {
    const made = await api.freeCopy(ids, target);
    bumpMoveStat(target);
    did(`Made ${noSpaceCopies(made.length)} ${inFolderName(target === null ? null : nameOfFolder(target))}`, async () => {
      await api.deleteItems(made);
      await api.deleteForever(made);
    });
    await reload({ quiet: true });
  };
  /** "Separate pictures without faces": into a new folder inside `parent` or a chosen one; moved or free-copied; one undo. */
  const separate = async (parent: number, items: Item[], target: SeparateTarget, copy: boolean) => {
    let to: number | null;
    let made: number | null = null;
    if ('newName' in target) {
      to = made = await api.createFolder(parent, target.newName);
    } else to = target.id;
    const ids = items.map((i) => i.id);
    const name = 'newName' in target ? target.newName : to === null ? null : nameOfFolder(to);
    const dropMade = async () => {
      if (made != null) await api.deleteFolder(made).catch(() => {});
    };
    if (copy) {
      const copies = await api.freeCopy(ids, to);
      did(`Made ${noSpaceCopies(copies.length)} ${inFolderName(name)}`, async () => {
        await api.deleteItems(copies);
        await api.deleteForever(copies);
        await dropMade();
      });
    } else {
      const byFolder = new Map(items.map((i) => [i.id, i.folderId ?? null] as const));
      const before = groupBy(ids, (id) => byFolder.get(id) ?? null);
      await api.moveItems(ids, to);
      bumpMoveStat(to);
      did(`Moved ${plural(ids.length, 'item')} to “${name}”`, async () => {
        const said = await moveHome(before);
        // (What couldn't go back is still in the new folder: that stays too.)
        if (!said) await dropMade();
        return said;
      }, async () => {
        if (made != null) await api.restoreFolder(made);
        await api.moveItems(ids, to);
      });
    }
    await reload({ quiet: true });
  };
  /** Your destination folders (the "Move to" submenu): the last three, then the ones used most. */
  const topFolders = (n: number, except: number[] = []) => {
    const byId = new Map(folders.map((f) => [f.id, f]));
    const ok = (id: number) => byId.has(id) && !except.includes(id);
    const last = moveRecent.current.filter(ok).slice(0, 3);
    const most = Object.entries(moveStats.current)
      .map(([id, c]) => [Number(id), c] as const)
      .filter(([id]) => ok(id) && !last.includes(id))
      .sort((a, b) => b[1] - a[1])
      .map(([id]) => id);
    return [...last, ...most].slice(0, n).map((id) => byId.get(id)!);
  };
  /**
   * The "Move to ›" list: person folders of the people in the picture first, then the folders
   * moved into last and most, then "Choose any folder…" (`any`: the searchable list of every folder).
   */
  const moveSub = (go: (f: FolderCard) => void, except: number[] = [], people: number[] = [], any?: () => void): MenuItem[] => {
    const persons = people.map((id) => folders.find((f) => f.id === id)).filter((f): f is FolderCard => !!f && !except.includes(f.id));
    const rest = topFolders(8, [...except, ...persons.map((f) => f.id)]);
    return [
      ...persons.map((f) => ({ label: f.name, hint: 'in this picture', onSelect: () => go(f) })),
      ...rest.map((f, k) => ({ label: f.name, hint: f.path.map((c) => c.name).join(' › ') || undefined, sepBefore: k === 0 && persons.length > 0, onSelect: () => go(f) })),
      ...(any ? [{ label: 'Choose any folder…', hint: 'search every folder', sepBefore: persons.length + rest.length > 0, onSelect: any }] : []),
    ];
  };
  const finishMerge = async (merged: Merged, target: FolderCard, sources: FolderCard[], trash: number[]) => {
    let m = merged;
    did(`Merged ${plural(sources.length, 'folder')} into “${target.name}”`, () => api.unmergeFolders(m),
      async () => { m = await api.mergeFolders(target.id, sources.map((f) => f.id), trash); });
    if (view.kind === 'folder' && sources.some((f) => f.id === view.id || folder?.path.some((c) => c.id === f.id))) setView({ kind: 'folder', id: target.id });
    else await reload({ quiet: true });
    setSelFolders(new Set());
    nav.refresh().catch(() => {});
  };
  const saveNote = async (isFolder: boolean, id: number, name: string, note: string | null) => {
    const old = await api.setNote(isFolder, id, note);
    did(note ? `Saved the note on “${name}”` : `Removed the note on “${name}”`, () => api.setNote(isFolder, id, old), () => api.setNote(isFolder, id, note));
    await wordsChanged(isFolder ? [] : [id]);
  };
  const showCopies = async (it: Item) => {
    const list = await api.itemCopies(it.id);
    setDialog({ t: 'copies', item: it, list });
  };
  const askDragOut = () => new Promise<boolean>((resolve) => setDialog({ t: 'dragOut', resolve }));
  const dragOut = (e: React.PointerEvent, ids: number[], fs: number[]) => {
    if (!inTauri || e.button !== 0) return;
    maybeDragOut(e.nativeEvent, ids, fs, askDragOut).then((r) => {
      const kept = (r === 'copied' || r === 'copying') && cfg.stripMetadata ? infoKeptText(infoKeptBy(ids.map((id) => itemById(id)?.name ?? ''))) : null;
      if (kept) say(`${kept}.`);
      if (r === 'confirmed') setNote({ text: 'Now drag them out of the window again to copy them.', at: 0 });
      else if (r === 'copied') setNote({ text: 'Copied out of the vault.', at: 0 });
      else if (r === 'copying') setNote({ text: 'Windows is copying them out of the vault. Leave it unlocked until that is done.', at: 0 });
      else if (r === 'error') setError(lastDragOutError());
    }).catch(() => {});
  };
  const pictures = (list: Item[]) => list.filter((i) => i.kind === 'image' || i.kind === 'gif');
  const visualItems = (list: Item[]) => list.filter((i) => i.kind === 'image' || i.kind === 'gif' || i.kind === 'video');
  const startSpeedRound = async (f: FolderCard | null, list?: Item[]) => {
    const items = pictures(list ?? (await api.queryItems({ folder: f?.id ?? null, recursive: true })));
    if (!items.length) return setNote({ text: 'No pictures to go through here.', at: 0 });
    nav.go({ name: 'viewer', items: items.map(fromItem), title: `Speed round · ${f?.name ?? viewTitle(view, folder)}`, auto: true, back: view, speedRound: true });
  };
  const startDuel = async (f: FolderCard | null, list?: Item[]) => {
    const items = visualItems(list ?? (await api.queryItems({ folder: f?.id ?? null, recursive: true })));
    if (duelPool(items).length < 2) return setNote({ text: `Duels need at least two pictures or videos${items.length < 2 ? '' : ' that aren’t set to “never comes up”'}.`, at: 0 });
    setDialog({ t: 'duel', items });
  };

  // ---- several folders ----------------------------------------------------------------

  /** Only the outermost of the selected folders (a subfolder goes along with its parent). */
  const topMost = (ids: Iterable<number>): FolderCard[] => {
    const set = new Set(ids);
    return folders.filter((f) => set.has(f.id) && !f.path.some((c) => set.has(c.id)));
  };
  /**
   * Click on a folder: select it (and, in the sidebar, open it). Ctrl adds or removes it,
   * Shift selects a range. A plain click starts a new selection, like a plain click on an item.
   */
  const folderClick = (e: React.MouseEvent, f: FolderCard, where: FolderPlace) => {
    // The same rule as items (selection.ts); a plain click also clears the items and, in the sidebar, opens it.
    const list = where === 'cards' ? cards : where === 'pinned' ? pinned : rail ? tree : visibleTree;
    // (A folder inside the open one: that one, not the open one with it, which is only selected because you are in it.)
    const was = f.path.some((c) => c.id === openHere) ? new Set([...selFolders].filter((id) => id !== openHere)) : selFolders;
    const p = folderPick(list.map((x) => x.id), was, folderAnchor, f.id, { ctrl: e.ctrlKey || e.metaKey, shift: e.shiftKey });
    setSelFolders(p.selected);
    setFolderAnchor(p.anchor);
    if (p.additive) return;
    setSelected(new Set());
    if (where !== 'cards') openFolder(f.id);
  };
  /** Where to go when the folder on screen (or one above it) is deleted: the deleted folder's parent. */
  const leaveDeleted = (fs: FolderCard[]): boolean => {
    // (The folder open now: you may have gone on to another one while this was being done.)
    const v = now.current.view;
    if (v.kind !== 'folder' || v.id == null) return false;
    const here = foldersNow.current.find((f) => f.id === v.id);
    const gone = fs.find((f) => f.id === v.id || here?.path.some((c) => c.id === f.id));
    if (!gone) return false;
    setView(gone.parentId == null ? { kind: 'folders' } : { kind: 'folder', id: gone.parentId });
    return true;
  };
  const askDeleteMany = () => {
    const fs = topMost(selFolders);
    if (!fs.length && !selected.size) return;
    askFolderTrash({ t: 'deleteMany', folders: fs, items: [...selected] });
  };
  /**
   * `picks`: originals with free copies, each with the copy that becomes the new original first.
   * `fromViewer`: deleted in the viewer, which is already showing the next one; the lists here load again when it closes.
   */
  const deleteMany = async (fs: FolderCard[], items: number[], picks: [number, number][] = [], fromViewer = false) => {
    // Gone from the screen right away (to the trash); the next picture is selected.
    const at = viewKRef.current;
    const gone = items.length > 0 && now.current.view.kind !== 'trash';
    // (The other ones of a picture with free copies show a mark for that: they are asked for again.)
    const linked = picks.length > 0 || items.some((id) => itemIndex.get(id)?.linked);
    const putBack = gone ? takeAway(items) : undefined;
    let links: CopyLinks[] = [];
    const go = async () => {
      links = [];
      for (const [old, next] of picks) links.push(await api.promoteCopy(old, next));
      if (fs.length) await api.deleteFolders(fs.map((f) => f.id));
      if (items.length) await api.deleteItems(items);
    };
    try {
      await go();
    } catch (e) {
      putBack?.();
      void reload({ quiet: true });
      throw e;
    }
    const what = [fs.length ? plural(fs.length, 'folder') : '', items.length ? plural(items.length, 'item') : ''].filter(Boolean).join(' and ');
    did(`Moved ${what} to the trash`, async () => {
      const said = await bringBack(items, fs.map((f) => f.id));
      for (const l of links) await api.restoreLinks(l);
      return said;
    }, go);
    noteBannerGone(items);
    if (fs.length && viewKRef.current === at) setSelFolders(new Set());
    if (!gone && viewKRef.current === at) setSelected(new Set());
    if (fromViewer) {
      if (frozen) itemsStale.current = true;
      else void reload({ quiet: true });
    } else if (!leaveDeleted(fs)) await reload({ quiet: true, around: gone && !fs.length && !linked && !now.current.view.filter });
    nav.refresh().catch(() => {});
  };
  const moveFolders = async (fs: FolderCard[], parent: number | null) => {
    const done: FolderCard[] = [];
    try {
      const todo = fs.filter((f) => f.parentId !== parent);
      const r = await api.moveFolders(todo.map((f) => [f.id, parent]));
      done.push(...todo.slice(0, r.done));
      if (r.error) throw new Error(r.error);
    } finally {
      if (done.length) {
        did(done.length === 1 ? `Moved “${done[0].name}”` : `Moved ${plural(done.length, 'folder')}`, async () => {
          const back = await api.moveFolders(done.map((f) => [f.id, f.parentId]));
          if (back.error) throw new Error(back.error);
        }, async () => {
          const again = await api.moveFolders(done.map((f) => [f.id, parent]));
          if (again.error) throw new Error(again.error);
        });
      }
      setSelFolders(new Set());
      await reload({ quiet: true });
    }
  };
  /** "Extract here": everything inside goes up one level; then ask about the empty folder. */
  const extractHere = async (f: FolderCard) => {
    try {
      const x = await api.extractFolder(f.id);
      setDialog({ t: 'extracted', folder: f, x });
      await reload({ quiet: true });
    } catch (err) {
      setError(errText(err));
    }
  };
  const finishExtract = async (f: FolderCard, x: Extracted, remove: boolean) => {
    if (remove) await api.deleteFolder(f.id);
    const n = x.items.length + x.folders.length;
    let out = x;
    did(`Extracted “${f.name}” (${plural(n, 'thing')} moved up)${remove ? ' and removed it' : ''}`, async () => {
      if (remove) await api.restoreFolder(f.id);
      await api.unextractFolder(f.id, out);
    }, async () => {
      out = await api.extractFolder(f.id);
      if (remove) await api.deleteFolder(f.id);
    });
    if (remove && view.kind === 'folder' && view.id === f.id) setView(x.parent == null ? { kind: 'folders' } : { kind: 'folder', id: x.parent });
    else await reload({ quiet: true });
    nav.refresh().catch(() => {});
  };

  /** Drag a folder (sidebar, pinned list or card) onto another folder or Top level. */
  const startFolderDrag = (e: React.PointerEvent, f: FolderCard) => {
    // Dragging one of several selected folders moves them all.
    const group = selFolders.has(f.id) && selFolders.size > 1 ? topMost(selFolders) : [f];
    const what = group.length > 1 ? plural(group.length, 'folder') : `“${f.name}”`;
    startMoveDrag(e, {
      label: (t) => {
        if (!t) return what;
        const to = targetFolder(t);
        return `Move ${what} ${to === null ? toFolder(null, group.length) : `into “${folders.find((x) => x.id === to)?.name ?? 'folder'}”`}`;
      },
      canDrop: (t) => {
        const to = targetFolder(t);
        if (group.every((g) => g.parentId === to)) return false;
        if (to === null) return true;
        const target = folders.find((x) => x.id === to);
        return !!target && group.every((g) => g.id !== to && !target.path.some((c) => c.id === g.id));
      },
      edges: true,
      onDrop: (t, edge, order) => {
        const to = targetFolder(t);
        if (edge && to != null) {
          (order?.startsWith('pin:') ? reorderPins(group, to, edge) : reorderFolders(group, to, edge)).catch((err) => setError(errText(err)));
          return;
        }
        if (group.length === 1) moveFolder(f, to).catch((err) => setError(errText(err)));
        else moveFolders(group, to).catch((err) => setError(errText(err)));
      },
    });
    dragOut(e, [], group.map((g) => g.id));
  };
  /**
   * Dragging to arrange only makes sense in your own order: while another sort is on,
   * switch to your own order, starting from what you see now. Returns how to undo that.
   */
  const ownOrderFirst = async (): Promise<(() => Promise<void>) | null> => {
    if (sideSort === 'own') return null;
    const was = sideSort;
    const wasPins = fprefs.pins;
    const before = await api.setFolderOrder(tree.map((f) => f.id));
    fprefs.setPins(pinned.map((f) => f.id));
    fprefs.setSide('own');
    return async () => {
      await api.restoreFolderOrder(before);
      fprefs.setPins(wasPins);
      fprefs.setSide(was);
    };
  };
  const switchedText = (what: string, switched: boolean) => (switched ? `${what} · switched to your own order` : what);
  /** Drop on a folder's top or bottom edge: put the dragged folders before / after it. */
  const reorderFolders = async (group: FolderCard[], targetId: number, edge: 'before' | 'after') => {
    const target = folders.find((x) => x.id === targetId);
    if (!target || group.some((g) => g.id === targetId)) return;
    if (group.some((g) => target.path.some((c) => c.id === g.id))) {
      setError("A folder can't be moved into itself.");
      return;
    }
    const unseed = await ownOrderFirst();
    const parent = target.parentId;
    const moving = group.filter((g) => g.parentId !== parent);
    const mv = await api.moveFolders(moving.map((g) => [g.id, parent]));
    if (mv.error) throw new Error(mv.error);
    // Siblings as you see them (after switching, your own order is what you saw).
    const siblings = tree.filter((x) => x.parentId === parent).map((x) => x.id);
    const order = placeIds(siblings, group.map((g) => g.id), targetId, edge);
    const before = await api.setFolderOrder(order);
    const label = group.length === 1 ? `Moved “${group[0].name}”` : `Moved ${plural(group.length, 'folder')}`;
    did(switchedText(label, !!unseed), async () => {
      await api.restoreFolderOrder(before);
      await api.moveFolders(moving.map((g) => [g.id, g.parentId]));
      if (unseed) await unseed();
    }, unseed ? undefined : async () => {
      const again = await api.moveFolders(moving.map((g) => [g.id, parent]));
      if (again.error) throw new Error(again.error);
      await api.setFolderOrder(order);
    });
    await reload({ quiet: true });
    nav.refresh().catch(() => {});
  };
  /** Drop on a pinned folder's edge: arrange the pinned list (pinning what wasn't pinned yet). */
  const reorderPins = async (group: FolderCard[], targetId: number, edge: 'before' | 'after') => {
    if (group.some((g) => g.id === targetId)) return;
    const unseed = await ownOrderFirst();
    const wasPins = unseed ? pinned.map((f) => f.id) : fprefs.pins;
    const current = pinned.map((f) => f.id);
    const newlyPinned = group.filter((g) => !g.pinned);
    for (const g of newlyPinned) await api.setPinned(g.id, true);
    const pins = placeIds(current, group.map((g) => g.id), targetId, edge);
    fprefs.setPins(pins);
    const label = newlyPinned.length ? `Pinned ${group.length === 1 ? `“${group[0].name}”` : plural(group.length, 'folder')}` : 'Arranged the pinned folders';
    did(switchedText(label, !!unseed), async () => {
      for (const g of newlyPinned) await api.setPinned(g.id, false);
      fprefs.setPins(wasPins);
      if (unseed) await unseed();
    }, unseed ? undefined : async () => {
      for (const g of newlyPinned) await api.setPinned(g.id, true);
      fprefs.setPins(pins);
    });
    if (newlyPinned.length) await reload({ quiet: true });
  };

  // ---- one set of actions ------------------------------------------------------------------
  /**
   * Everything you can do with a selection (items, folders or both), defined once.
   * The right-click menus (an item, several items, several folders, the viewer's),
   * the bottom bar and the keys all come from this list, so the same thing can be
   * done the same way wherever it shows.
   */
  type Act = {
    id: string; label: string; hint?: string; icon?: React.ReactNode; danger?: boolean; sepBefore?: boolean; sub?: MenuItem[];
    /** In the bottom bar ('pinned': always at its right end), with this shorter label. */
    bar?: boolean | 'pinned'; barLabel?: string; title?: string;
    /** Not in right-click menus (the bar only). */
    noMenu?: boolean;
    /** In right-click menus, inside this submenu (keeps the menus short). */
    group?: string;
    /** In right-click menus only, not the bottom bar. */
    menuOnly?: boolean;
    /** Shown greyed out in menus (left out of the bottom bar). */
    disabled?: boolean;
    run: () => void;
  };
  /** The items inside these folders (and subfolders) plus these items, selected ones first. */
  const mediaOf = async (fs: FolderCard[], ids: number[]): Promise<Item[]> => {
    const out = new Map<number, Item>();
    const want = new Set(ids);
    for (const it of shown) if (want.has(it.id)) out.set(it.id, it);
    for (const id of ids) if (!out.has(id)) { const it = itemById(id) ?? (await api.getItem(id).catch(() => null)); if (it) out.set(id, it); }
    for (const f of fs) {
      for (const it of await api.queryItems({ folder: f.id, recursive: true })) {
        if (!out.has(it.id)) out.set(it.id, it);
        known.current.set(it.id, it);
      }
    }
    return [...out.values()];
  };
  const mediaActions = (fs: FolderCard[], ids: number[], anchor: Item | null, people: number[] = []): Act[] => {
    const nF = fs.length;
    const nI = ids.length;
    const itemsOnly = nF === 0;
    const one = itemsOnly && nI === 1 ? anchor ?? itemById(ids[0]) ?? null : null;
    const oneFolder = nF === 1 && !nI ? fs[0] : null;
    const many = nI > 1 || nF > 1 || (nI > 0 && nF > 0);
    const what = oneFolder ? `“${oneFolder.name}”` : one ? `“${one.name}”`
      : [nF ? plural(nF, 'folder') : '', nI ? plural(nI, 'item') : ''].filter(Boolean).join(' and ');
    const selIdSet = new Set(ids);
    const shownSel = shown.filter((x) => selIdSet.has(x.id));
    const failed = (p: Promise<unknown> | unknown) => {
      if (p instanceof Promise) p.catch((e) => setError(errText(e)));
    };
    /** Run on every item (folders count as all the items inside them). */
    const onAll = (fn: (list: Item[]) => unknown) => () => {
      failed((async () => {
        const list = await mediaOf(fs, ids);
        if (!list.length) return setNote({ text: 'There is nothing inside the selected folders.', at: 0 });
        await fn(list);
      })());
    };
    const inside = itemsOnly ? '' : ' (everything inside)';
    if (inTrash) {
      return [
        ...(one ? [{ id: 'open', label: 'Open', hint: 'Enter', run: () => playItems(false, one.id) }] : []),
        { id: 'restore', label: nI > 1 ? `Restore ${nI} items` : 'Restore', barLabel: 'Restore', icon: <RestoreIcon />, bar: true, run: () => restoreItems(ids) },
        { id: 'delete', label: 'Delete for good…', danger: true, sepBefore: true, bar: 'pinned', hint: 'Delete',
          run: () => setDialog({ t: 'forever', ids, folder: null, what: nI > 1 ? plural(nI, 'item') : one ? `“${one.name}”` : plural(nI, 'item') }) },
      ];
    }
    const allFav = itemsOnly && ids.every((id) => itemById(id)?.favourite);
    // Only music and other files picked: nothing to show, scan or turn into pictures (kinds.ts).
    const keptOnly = itemsOnly && nI > 0 && ids.every((id) => storedOnly(itemById(id)?.kind));
    const pics = itemsOnly ? ids.filter((id) => itemById(id)?.kind === 'image') : [];
    const movs = itemsOnly ? ids.filter((id) => itemById(id)?.kind === 'video' || itemById(id)?.kind === 'gif') : [];
    const viewable = itemsOnly ? ids.filter((id) => { const it = itemById(id); return !!it && canMakeViewable(it); }) : [];
    const picList = pictures(shownSel);
    const home = one && one.folderId != null ? folders.find((f) => f.id === one.folderId) ?? null : null;
    const here = view.kind === 'folder' ? view.id : undefined;
    const fRefs = fs.map((x) => ({ id: x.id, name: x.name, person: x.person }));
    const openMovePicker = () => (itemsOnly ? setDialog({ t: 'moveItems', ids }) : !nI && nF > 1 ? setDialog({ t: 'moveFolders', folders: fs }) : setDialog({ t: 'moveMixed', folders: fs, ids }));
    const acts: (Act | false | null)[] = [
      oneFolder && here !== oneFolder.id && { id: 'open', label: 'Open', hint: 'Enter', icon: <FolderIcon size={14} />, bar: true, title: 'Enter', run: () => openFolder(oneFolder.id) },
      one && { id: 'open', label: 'Open', hint: 'Enter', run: () => playItems(false, one.id) },
      !keptOnly && { id: 'play', label: nI > 1 && itemsOnly ? 'Play these as a slideshow' : one ? 'Slideshow from here' : 'Slideshow', barLabel: 'Play', icon: <PlayIcon size={13} />, bar: true,
        title: 'Slideshow of everything selected (folders: everything inside)',
        run: itemsOnly && one ? () => playItems(true, one.id) : onAll((list) => playList(list, true, itemsOnly ? ids[0] : undefined, oneFolder ? oneFolder.name : 'Selection')) },
      one && !(view.kind === 'folder' && view.id === one.folderId) && { id: 'showFolder', label: 'Show in its folder', run: () => showInFolder(one) },
      one && view.kind === 'search' && { id: 'why', label: 'Why is this here?', hint: 'what matched', run: () => setDialog({
        t: 'why', item: one, query: { kind: 'search', tags: view.tags, names: view.names, people: view.people ?? [], within: view.within },
      }) },
      one && ['image', 'gif', 'video'].includes(one.kind) && { id: 'similar', label: 'Find similar', run: () => { setView({ kind: 'similar', id: one.id, name: one.name }); showItem(one.id); } },
      itemsOnly && view.kind === 'viewed' && { id: 'unview', label: 'Take off this list', hint: 'as if not viewed', run: () => void unview(ids) },
      { id: 'fav', sepBefore: true, label: itemsOnly ? (allFav ? 'Remove from favourites' : 'Add to favourites') : 'Favourite everything inside',
        barLabel: allFav ? 'Unfavourite' : 'Favourite', icon: <HeartIcon size={14} />, bar: true,
        run: itemsOnly ? () => setFav(ids, !allFav) : onAll((list) => setFav(list.map((i) => i.id), !list.every((i) => i.favourite))) },
      { id: 'tags', label: `Tags…${inside}`, hint: 'T', barLabel: 'Tag…', icon: <TagIcon />, bar: true, title: nF ? 'Tags every item inside the selected folders too (T)' : 'Tags of what is selected (T)',
        run: itemsOnly ? () => setDialog({ t: 'tagItems', ids }) : onAll((list) => setDialog({ t: 'tagItems', ids: list.map((i) => i.id) })) },
      { id: 'weight', label: `How often ${one ? 'it comes' : 'they come'} up…${inside}`, hint: one ? howOften(one.weight) : undefined, barLabel: 'How often…', title: 'How often they come up when the sort is “Random, some more often”', icon: <WeightIcon />, bar: true,
        run: itemsOnly ? () => setDialog({ t: 'weight', ids, current: one?.weight ?? itemById(ids[0])?.weight ?? 1 }) : onAll((list) => setDialog({ t: 'weight', ids: list.map((i) => i.id), current: list[0].weight ?? 1 })) },
      { id: 'move', label: 'Move to…', icon: <MoveIcon />, bar: true,
        run: () => openMovePicker(),
        sub: itemsOnly
          ? moveSub((to) => failed(moveItems(ids, to.id)), one?.folderId != null ? [one.folderId] : [], people, () => openMovePicker())
          : moveSub((to) => failed(!nI ? moveFolders(fs, to.id) : moveMixed(fs, ids, to.id)), fs.map((x) => x.id), [], () => openMovePicker()) },
      itemsOnly && { id: 'freeCopy', label: 'Copy to…', hint: 'takes no space', title: 'They stay here too; a copy takes no space', bar: true,
        run: () => setDialog({ t: 'freeCopy', ids }), sub: moveSub((to) => failed(freeCopyTo(ids, to.id)), [], people, () => setDialog({ t: 'freeCopy', ids })) },
      { id: 'cut', label: 'Cut', hint: 'Ctrl+X', sepBefore: true, run: () => clipThese('cut', fs.map((x) => x.id), ids) },
      { id: 'copy', label: 'Copy', hint: 'Ctrl+C', run: () => clipThese('copy', fs.map((x) => x.id), ids) },
      oneFolder && (clipboard || inTauri) && { id: 'paste', label: 'Paste here', hint: 'Ctrl+V', run: () => failed(paste(oneFolder.id)) },
      one && one.linked && { id: 'copies', label: one.copyOf != null ? 'Show the original and other copies' : 'Show its copies', run: () => failed(showCopies(one)) },
      { id: 'rename', label: many ? `Rename ${plural(nI + nF, nF && nI ? 'thing' : nF ? 'folder' : 'item')}…` : 'Rename…', barLabel: 'Rename…', hint: 'F2', title: 'F2', bar: true, run: () => {
        const entries: RenameEntry[] = [
          ...fs.map((f): RenameEntry => ({ kind: 'folder', id: f.id, name: f.name })),
          ...(shownSel.length === nI ? shownSel : ids.map((id) => itemById(id)).filter((i): i is Item => !!i))
            .map((x): RenameEntry => ({ kind: 'item', id: x.id, name: x.name, ext: x.ext })),
        ];
        if (entries.length) setDialog({ t: 'renameMany', entries });
      } },
      (one || oneFolder) && { id: 'note', label: 'Note…', hint: (one ?? oneFolder)?.note ? 'has a note' : undefined, bar: true,
        run: () => (one ? setDialog({ t: 'note', folder: false, id: one.id, name: one.name, note: one.note }) : setDialog({ t: 'note', folder: true, id: oneFolder!.id, name: oneFolder!.name, note: oneFolder!.note })) },
      oneFolder && { id: 'look', label: 'Colour and emoji…', bar: true, run: () => setDialog({ t: 'look', folder: oneFolder }) },
      home && !keptOnly && { id: 'cover', label: `Use as cover of “${home.name}”`, barLabel: 'Set as folder cover', bar: true, run: () => coverSet(home.id, one!.id) },
      !nI && nF >= 2 && { id: 'merge', label: 'Merge into one…', hint: 'asks first', barLabel: 'Merge…', bar: true, run: () => setDialog({ t: 'merge', folders: fs }) },
      oneFolder && { id: 'qsort', label: 'Quick sort', hint: 'send items to folders fast', bar: true, run: () => setDialog({ t: 'quickSort', folder: oneFolder }) },
      itemsOnly && nI > 1 && !keptOnly && { id: 'qsort', label: 'Quick sort these', barLabel: 'Quick sort', hint: 'send each to a folder', title: 'Go through them one by one and send each to a folder', bar: true,
        run: () => setDialog({ t: 'quickSort', folder: null, only: { ids, name: plural(nI, 'item') } }) },
      !keptOnly && { id: 'faces', group: 'Faces', label: 'Scan for faces', sepBefore: true, bar: true, run: itemsOnly ? () => failed(scanFaces({ ids }, what)) : onAll((list) => scanFaces({ ids: list.map((i) => i.id) }, what)) },
      !keptOnly && (itemsOnly || oneFolder) && { id: 'sortPeople', group: 'Faces', label: 'Sort into person folders…', hint: 'recognised people',
        run: () => openSortAll(true, itemsOnly ? { ids, label: what } : { folder: oneFolder!.id, label: what }) },
      // Faces and look-alikes for a selection too (folders: everything inside).
      !oneFolder && !keptOnly && { id: 'delFaces', group: 'Faces', label: 'Delete face data…', hint: 'faces found in these', run: onAll((list) => setDialog({ t: 'delFacesItems', ids: list.map((i) => i.id), what })) },
      !oneFolder && !keptOnly && { id: 'separate', group: 'Faces', label: 'Separate pictures without faces…', hint: 'move them to a folder',
        run: onAll((list) => {
          const at = view.kind === 'folder' && view.id != null ? folders.find((f) => f.id === view.id) : folders.find((f) => f.id === list[0].folderId);
          if (!at) return setNote({ text: 'Open a folder first: the pictures are separated into a folder inside it.', at: 0 });
          setDialog({ t: 'separate', folder: { id: at.id, name: at.name }, items: list, what });
        }) },
      !oneFolder && !keptOnly && (many || nF > 0) && { id: 'looks', group: 'Faces', label: 'Find look-alikes among these',
        run: onAll((list) => setView({ kind: 'lookalikes', folder: null, only: list.map((i) => i.id), onlyLabel: what })) },
      one && one.thumb === 'failed' && one.kind === 'video' && !isPhoneOriginal(one) && { id: 'playable', label: 'Make a playable copy', hint: 'converts to MP4', run: () => setDialog({ t: 'convert', items: [one], target: 'mp4' }) },
      // Items the window can't show itself (HEIC, MOV…), also ones an older build kept as plain files.
      viewable.length > 0 && { id: 'viewable', label: viewable.length > 1 ? 'Make viewable copies' : 'Make a viewable copy', hint: 'JPG or MP4, beside it',
        run: () => failed(api.makeViewable(viewable).then((r) => {
          say(viewableText(r), r.noTool ? 'problem' : r.copying + r.shown ? 'done' : 'note');
          if (!r.shown) return;
          kickThumbnails();
          return reload({ quiet: true });
        })) },
      itemsOnly && !keptOnly && { id: 'thumbAgain', label: nI > 1 ? 'Make the thumbnails again' : 'Make the thumbnail again', hint: one?.thumb === 'failed' ? 'it failed before' : undefined,
        title: "For a thumbnail that is missing or came out wrong; preview clips that failed are tried again too", run: () => failed(api.thumbsAgain(ids).then((n) => {
          if (!n) return say('There is no thumbnail to make for this.', 'note');
          kickThumbnails();
          reloadCalmly();
        })) },
      !keptOnly && { id: 'convert', label: `Convert to…${inside}`, barLabel: 'Convert…', bar: true, run: itemsOnly && shownSel.length === nI ? () => setDialog({ t: 'convert', items: shownSel }) : onAll((list) => setDialog({ t: 'convert', items: list })) },
      // "Models in use": only the depth and outline models chosen in the 3D settings.
      ...([[false, true], [false, false], [true, true], [true, false]] as const).map(([faces, inUse], k) => {
        const label = `${faces ? 'Pictures with faces only' : 'Prepare 3D data'}, ${inUse ? 'models in use' : 'every installed model…'}`;
        const hint = faces ? 'scanned ones' : inUse ? 'the ones chosen in 3D settings' : 'takes longer, asks first';
        const go = () => !inUse ? setDialog({ t: 'prepAll', request: itemsOnly ? { what, filters: [], ids: pics, onlyFaces: faces } : { what: nF === 1 ? `“${fRefs[0].name}”` : plural(nF, 'folder'), filters: folderFilters(fRefs, true), onlyFaces: faces } }) : prepNote(itemsOnly ? prepareItems(pics, what, faces, inUse)
          : nF === 1 ? prepareFolder(fRefs[0], faces, inUse) : prepareFolders(fRefs, plural(nF, 'folder'), faces, inUse), what, faces, inUse);
        return (itemsOnly ? pics.length > 0 : true) && { id: `prep3d-${k}`, group: '3D data', label, hint, sepBefore: k === 2, run: go };
      }),
      (itemsOnly ? movs.length > 0 : true) && { id: 'prep3dMoving', group: '3D data', label: 'Prepare 3D for videos and GIFs…', hint: 'once, then they play in 3D', sepBefore: true,
        run: onAll((list) => setDialog({ t: 'prep3d', what, items: moving3d(list) })) },
      (itemsOnly ? pics.length + movs.length > 0 : !nI) && { id: 'del3d', group: '3D data', label: 'Delete 3D data…', hint: 'choose which', run: () => setDialog({ t: 'del3d', what, folders: fRefs, ids: pics, movingIds: movs }) },
      // Several folders: preview clips off / on for all of them (one folder: its own menu has it).
      nF > 1 && !nI && { id: 'previewsOff', label: "Don't make preview clips here", hint: 'subfolders too', sepBefore: true, run: () => setPreviewClips(fs, true) },
      nF > 1 && !nI && fs.some((f) => previewsOff.has(f.id)) && { id: 'previewsOn', label: 'Make preview clips here again', hint: 'subfolders too', run: () => setPreviewClips(fs, false) },
      nF > 1 && !nI && fs.some((f) => f.leftOut == null) && { id: 'leaveOut', label: LEAVE_OUT, hint: 'subfolders too', menuOnly: true, run: () => setLeftOut(fs, true) },
      nF > 1 && !nI && fs.some((f) => f.leftOut === f.id) && { id: 'leaveIn', label: 'Let them come up by themselves again', menuOnly: true, run: () => setLeftOut(fs, false) },
      nF > 1 && !nI && { id: 'previewsDel', label: 'Delete preview clips here…', hint: 'subfolders too', run: () => setDialog({ t: 'delPreviews', folders: fs }) },
      !keptOnly && { id: 'gif', label: 'Create GIF or video…', barLabel: 'Create GIF…', bar: true, noMenu: itemsOnly && picList.length < 2,
        run: itemsOnly && shownSel.length === nI ? () => (picList.length < 2 ? setNote({ text: 'Select at least two pictures to make a GIF or video.', at: 0 }) : setDialog({ t: 'animation', items: picList }))
          : onAll((list) => {
            const p = pictures(list);
            if (p.length < 2) setNote({ text: 'Select at least two pictures to make a GIF or video.', at: 0 });
            else setDialog({ t: 'animation', items: p });
          }) },
      !keptOnly && { id: 'speed', group: 'More ways to play', label: 'Speed round', hint: 'favourite fast', bar: true, title: 'Pictures flash by; press F to favourite',
        run: onAll((list) => startSpeedRound(oneFolder, list)) },
      !keptOnly && (many || nF > 0) && { id: 'duel', group: 'More ways to play', label: itemsOnly ? 'Duel these' : 'Duel', hint: 'pick the one you like more', barLabel: 'Duel', bar: true, title: 'Pick the better of two: what you pick comes up more often',
        run: onAll((list) => startDuel(null, list)) },
      oneFolder && { id: 'slots', group: 'More ways to play', label: 'Slot machine', hint: 'feeling lucky?', bar: true, title: 'Spin three reels of pictures from this folder', run: () => setDialog({ t: 'slots', folder: oneFolder }) },
      !keptOnly && { id: 'museum', group: 'More ways to play', label: 'Walk through as a museum', hint: '3D', bar: true, title: 'A 3D gallery of these pictures',
        run: onAll((list) => openMuseum(oneFolder ? oneFolder.name : one ? one.name : 'Selection', list, (text) => setNote({ text, at: 0 }))) },
      !keptOnly && (many || nF > 0) && { id: 'river', group: 'More ways to play', label: 'Discovery river', hint: 'drift through them', bar: true, title: 'These pictures and videos float past in a slow river',
        run: onAll((list) => openRiver(oneFolder ? oneFolder.name : 'Selection', 'Discovery river', list, (text) => setNote({ text, at: 0 }))) },
      { id: 'share', group: 'Share and export', label: 'Share as encrypted .7z…', barLabel: 'Share as .7z…', title: 'A password-protected archive', sepBefore: true, bar: true,
        run: () => setDialog({ t: 'share', ids, folders: fs.map((f) => f.id), what }) },
      { id: 'export', group: 'Share and export', label: 'Export decrypted…', barLabel: 'Export…', icon: <ExportIcon />, title: 'Write unencrypted copies to a folder', bar: true,
        run: oneFolder ? () => setDialog({ t: 'export', request: { folder: oneFolder.id }, what })
          : itemsOnly ? () => setDialog({ t: 'export', request: { ids }, what }) : onAll((list) => setDialog({ t: 'export', request: { ids: list.map((i) => i.id) }, what })) },
      // Wi-Fi transfer: only once a phone is paired. While it is away, they wait for it.
      phone.paired && { id: 'phone', group: 'Share and export', label: 'Send to phone', bar: true, barLabel: 'Send to phone',
        icon: <PhoneIcon size={14} />, hint: sendHint(phone), title: sendTitle(phone), run: () => void sendToPhone(ids, fs.map((f) => f.id)) },
      { id: 'delete', label: itemsOnly ? 'Move to trash' : 'Move to trash…', hint: 'Delete', barLabel: 'Move to trash', icon: <TrashIcon />,
        danger: true, sepBefore: true, bar: 'pinned', title: 'Moves to the trash (Delete key · Ctrl+Z to undo)',
        run: itemsOnly ? () => failed(trashItems(ids)) : () => askFolderTrash({ t: 'deleteMany', folders: fs, items: ids }) },
    ];
    return acts.filter((a): a is Act => !!a);
  };
  // The viewer's right-click menu offers the same actions (itemmenu.ts).
  const itemMenuRef = useRef<(id: number, leaveOut: string[]) => Promise<MenuItem[]>>(async () => []);
  itemMenuRef.current = async (id, leaveOut) => {
    // (On this page as it is now, else asked for each time: one kept from before can have an old heart or weight.)
    const it = itemIndex.get(id) ?? (await api.getItem(id));
    if (it.deletedAt != null) return [];
    known.current.set(id, it);
    const people = await peopleIn([id]);
    return menuOf(mediaActions([], [id], it, people).filter((a) => !leaveOut.includes(a.id)));
  };
  // …and its Delete key, the same way as here (asks first about an original with free copies).
  const trashRef = useRef<(id: number, going: () => void) => Promise<boolean>>(async () => false);
  trashRef.current = async (id, going) => {
    const groups = await originalsWithCopies([id]);
    if (groups.length) {
      // Asks first (it has free copies); the viewer moves on once you've chosen.
      return new Promise<boolean>((resolve) => setDialog({ t: 'deleteOriginal', groups, ids: [id], folders: [], done: resolve }));
    }
    going();
    await deleteMany([], [id], [], true);
    return true;
  };
  useEffect(() => {
    if (covered) return; // (its questions couldn't be seen)
    setItemMenuProvider((id, leaveOut) => itemMenuRef.current(id, leaveOut));
    setItemTrasher((id, going) => trashRef.current(id, going));
    return () => {
      setItemMenuProvider(null);
      setItemTrasher(null);
    };
  }, [covered]);
  /** The actions as a right-click menu. */
  const menuOf = (acts: Act[]): MenuItem[] => {
    const out: MenuItem[] = [];
    const groups = new Map<string, MenuItem>();
    for (const a of acts) {
      if (a.noMenu) continue;
      const item: MenuItem = { label: a.label, hint: a.hint, danger: a.danger, disabled: a.disabled, sepBefore: a.sepBefore, sub: a.sub, onSelect: a.run };
      if (!a.group) {
        out.push(item);
        continue;
      }
      // The first of a group puts the submenu where it stands.
      let g = groups.get(a.group);
      if (!g) {
        g = { label: a.group, subOnly: true, sepBefore: a.sepBefore, sub: [], onSelect: () => {} };
        groups.set(a.group, g);
        out.push(g);
      }
      g.sub!.push({ ...item, sepBefore: g.sub!.length > 0 && !!item.sepBefore });
    }
    // A group of one is just that item.
    return out.map((m) => (m.subOnly && m.sub?.length === 1 && groups.get(m.label) === m ? { ...m.sub[0], sepBefore: m.sepBefore } : m));
  };
  /** The actions as the bottom bar's buttons. */
  const barOf = (acts: Act[]): BarAction[] => acts.filter((a) => a.bar && !a.menuOnly && !a.disabled).map((a) => ({
    key: a.id, label: a.barLabel ?? a.label, icon: a.icon, title: a.title, danger: a.danger, pinned: a.bar === 'pinned', onClick: a.run,
  }));

  const folderContext = (e: React.MouseEvent, f: FolderCard) => {
    e.preventDefault();
    if (selFolders.has(f.id) && selFolders.size > 1) {
      const fs = topMost(selFolders);
      setCtx({ x: e.clientX, y: e.clientY, title: plural(fs.length, 'folder'), items: menuOf(mediaActions(fs, [], null)) });
      return;
    }
    // Right-clicking a folder selects it (as with items), so the bar and keys act on what the menu shows.
    if (!selFolders.has(f.id)) {
      setSelFolders(new Set([f.id]));
      setSelected(new Set());
      setFolderAnchor(f.id);
    }
    setCtx({ x: e.clientX, y: e.clientY, title: f.name, items: folderMenu(f) });
    // Whether this folder has a banner (only the open folder's is loaded): the menu fills in when known.
    if (!bannerKnown.current.has(f.id) && banner?.folder !== f.id) {
      api.folderBanner(f.id).then((b) => {
        bannerKnown.current.set(f.id, b);
        setCtx((c) => (c && c.title === f.name ? { ...c, items: folderMenuRef.current(f) } : c));
      }).catch(() => {});
    }
  };

  /** Person folders of the people recognised in these items (for "Move to"); quick, local. */
  const peopleIn = async (ids: number[]): Promise<number[]> => {
    try {
      const r = await Promise.race([
        api.facesOfMany(ids.slice(0, 60)),
        new Promise<[number, FaceBox[]][]>((res) => setTimeout(() => res([]), 250)),
      ]);
      const count = new Map<number, number>();
      for (const [, fs] of r) for (const p of new Set(fs.map((f) => f.person).filter((x): x is number => x != null))) count.set(p, (count.get(p) ?? 0) + 1);
      return [...count].sort((a, b) => b[1] - a[1]).slice(0, 4).map(([p]) => p);
    } catch {
      return [];
    }
  };
  const itemContext = async (e: React.MouseEvent, it: Item) => {
    const at = { clientX: e.clientX, clientY: e.clientY };
    // Right-clicking outside the selection selects just that item.
    let sel = selected;
    if (!selected.has(it.id)) {
      sel = new Set([it.id]);
      setSelected(sel);
      setAnchor(it.id);
      setCursor(it.id);
      setSelFolders(new Set());
    }
    const ids = [...sel];
    const many = ids.length > 1;
    const title = many ? `${ids.length} items` : it.name;
    // The menu opens at once; the people in the picture ("Move to" their folders) join when known.
    setCtx({ x: at.clientX, y: at.clientY, title, items: menuOf(mediaActions([], ids, it, [])) });
    if (inTrash) return;
    const people = await peopleIn(ids);
    if (people.length) setCtx((c) => (c && c.title === title && c.x === at.clientX && c.y === at.clientY ? { ...c, items: itemMenuRef2.current(ids, it, people) } : c));
  };
  const itemMenuRef2 = useRef<(ids: number[], it: Item, people: number[]) => MenuItem[]>(() => []);
  itemMenuRef2.current = (ids, it, people) => menuOf(mediaActions([], ids, it, people));

  // ---- the top bar: your buttons in your order (right-click → Customise top bar) ----------
  const [topEdit, setTopEdit] = useState(false);
  const topButtons: Record<string, { label: string; node: React.ReactNode }> = {
    dice: { label: 'Random journey', node: <button type="button" className="btn btn-icon btn-sm" aria-label="Random journey" title="Random journey: jump to a random item in a random folder" onClick={randomJourney}><DiceIcon /></button> },
    faces: { label: 'Face boxes', node: <button type="button" className={`btn btn-icon btn-sm${faceBoxesOn ? ' accent-soft' : ''}`} aria-pressed={faceBoxesOn} aria-label="Face boxes"
      title={faceBoxesOn ? 'Face boxes are on: squares and name tags around known faces. Click to turn off.' : 'Show squares and name tags around faces (in the grid and the viewer)'}
      onClick={() => setFaceBoxes(!faceBoxesOn)}><FaceIcon size={15} /></button> },
    preview: { label: 'Preview', node: <Dropdown label={`Preview: ${preview === 'all' ? 'all' : preview === 'hover' ? 'hover' : 'off'} ▾`} title="Play videos and GIFs in the grid (always muted)"
      items={[
        ...PREVIEWS.map((p) => ({ label: p.label, hint: p.hint, checked: p.id === preview, onSelect: () => saveCfg({ preview: p.id }) })),
        { label: 'Show the whole video on hover', hint: 'uncropped', checked: !!cfg.wholeOnHover, sepBefore: true,
          disabled: preview === 'off', onSelect: () => saveCfg({ wholeOnHover: !cfg.wholeOnHover }) },
        { label: 'Video quality: automatic', hint: 'real videos when your PC keeps up', checked: (cfg.previewQuality ?? 'auto') === 'auto', sepBefore: true,
          disabled: preview === 'off', onSelect: () => saveCfg({ previewQuality: 'auto' }) },
        { label: 'Video quality: tiny clips only', hint: 'lightest; hover still plays the video', checked: cfg.previewQuality === 'tiny',
          disabled: preview === 'off', onSelect: () => saveCfg({ previewQuality: 'tiny' }) },
      ]} /> },
    slideshow: { label: 'Slideshow', node: <button type="button" className="btn btn-sm" onClick={() => playItems(true)} disabled={!shown.length || inTrash}
      title="Play everything shown here as a slideshow"><PlayIcon size={14} /> Slideshow</button> },
    multi: { label: 'Multi-screen', node: <button type="button" className="btn btn-sm" onClick={() => nav.go({ name: 'multi', back: view })}><GridIcon /> Multi-screen</button> },
    import: { label: 'Import', node: <Dropdown className="btn btn-sm btn-primary" label={<><ImportIcon /> Import</>} items={[
      { label: 'Files (any kind) or archives (.7z, .zip)…', onSelect: () => pickAndImport(false) },
      { label: 'Folders…', onSelect: () => pickAndImport(true) },
      { label: 'Files, keeping archives packed…', hint: 'stored as they are', onSelect: () => pickAndImport(false, true) },
    ]} /> },
    tags: { label: 'Tags', node: <button type="button" className="btn btn-icon btn-sm" aria-label="Tags" title="Tags: rename, merge, colour, delete" onClick={() => setDialog({ t: 'tags' })}><TagIcon /></button> },
    stats: { label: 'Statistics', node: <button type="button" className={`btn btn-icon btn-sm${view.kind === 'stats' ? ' accent-soft' : ''}`} aria-label="Statistics" title="Statistics"
      onClick={() => setView({ kind: 'stats' })}><ChartIcon /></button> },
    help: { label: 'Shortcuts', node: <button type="button" className="btn btn-icon btn-sm" aria-label="Shortcuts" title="Keyboard and mouse shortcuts (?)" onClick={showHelp}><HelpIcon /></button> },
    settings: { label: 'Settings', node: <button type="button" className="btn btn-icon btn-sm" aria-label="Settings" onClick={() => nav.go({ name: 'settings' })}><GearIcon /></button> },
    lock: nav.app.session?.hasPassword === false
      ? { label: 'Close vault', node: <button type="button" className="btn btn-icon btn-sm" aria-label="Close vault" title={`Close the vault, back to the vault list (${panicKeyNow()})`} onClick={() => requestLock()}><LeaveIcon size={16} /></button> }
      : { label: 'Lock', node: <button type="button" className="btn btn-icon btn-sm" aria-label="Lock vault" title={`Lock (${panicKeyNow()})`} onClick={() => requestLock()}><LockIcon size={16} /></button> },
  };
  const TOP_DEFAULT = ['dice', 'faces', 'preview', 'slideshow', 'multi', 'import', 'stats', 'help', 'settings', 'lock'];
  const savedTop = (look.topBar ?? []).filter((k) => topButtons[k]);
  const topOrder = savedTop.length ? (savedTop.includes('settings') ? savedTop : [...savedTop, 'settings']) : TOP_DEFAULT;
  const setTopOrder = (list: string[]) => saveCfg({ look: { ...look, topBar: list } });
  const moveTop = (k: string, before: string) => {
    if (!k || k === before) return;
    const list = topOrder.filter((x) => x !== k);
    list.splice(Math.max(0, list.indexOf(before)), 0, k);
    setTopOrder(list);
  };
  const hiddenTop = Object.keys(topButtons).filter((k) => !topOrder.includes(k));

  // ---- the bottom bar: what is selected, and one set of actions for all of it ------------

  // Called as a function (not <SelectionBar />) so the bar keeps its state between renders.
  const selectionBar = () => {
    const fs = topMost(selFolders);
    const nF = fs.length;
    const nI = selected.size;
    if (looks) {
      const bytes = items.filter((i) => selected.has(i.id)).reduce((a, i) => a + i.size, 0);
      return (
        <ActionBar summary={nI ? <><b>{plural(nI, 'picture')} marked</b> · {formatBytes(bytes)}</> : <span className="faint">Nothing marked</span>}
          actions={nI ? [
            { key: 'trash', label: `Move ${plural(nI, 'marked picture')} to the trash`, icon: <TrashIcon />, danger: true, pinned: true,
              title: 'Asks first · Ctrl+Z undoes it', onClick: () => setDialog({ t: 'deleteMany', folders: [], items: selIds }) },
          ] : []}
          end={<button type="button" className="link" onClick={markAgain} title="Back to what was marked at the start">Reset marks</button>} />
      );
    }
    if (!nF && !nI) {
      return (
        <ActionBar summary={<span className="faint">{gridView ? `${count(shown.length)} items` : ''}{cards.length && !inTrash ? `${gridView ? ' · ' : ''}${plural(cards.length, 'folder')}` : ''}</span>}
          actions={[]}
          end={gridView && shown.length > 0 ? <button type="button" className="link" onClick={selectAll} title="Ctrl+A">Select all</button> : undefined} />
      );
    }
    const summary = nF === 1 && !nI ? <><b>“{fs[0].name}”</b> selected</>
      : <><b>{[nF ? plural(nF, 'folder') : '', nI ? plural(nI, 'item') : ''].filter(Boolean).join(' and ')}</b> selected</>;
    const clear = (
      <>
        {gridView && !allSelected && shown.length > nI && (
          <button type="button" className="link" onClick={selectAll} title="Ctrl+A">Select all {count(shown.length)}</button>
        )}
        <button type="button" className="link" title="Esc" onClick={() => { setSelected(new Set()); setSelFolders(new Set()); }}>Clear</button>
      </>
    );
    // The same actions as the right-click menus (mediaActions), as buttons.
    return <ActionBar summary={summary} actions={barOf(mediaActions(fs, selIds, null))} end={clear} />;
  };

  // ---- render ---------------------------------------------------------------------------

  const visibleTree = useSameList(useMemo(() => tree.filter((f) => !f.path.some((c) => collapsed.has(c.id))), [tree, collapsed]));
  /** The folder panel while its edge is dragged (saved when let go): compact or not, and its width. */
  const [sideLive, setSideLive] = useState<{ rail: boolean; width: number } | null>(null);
  const sideCol = useRef<HTMLDivElement>(null);
  const rail = sideLive ? sideLive.rail : !!cfg.look?.sidebarRail;
  const sideW = cleanSideWidth(sideLive?.width ?? cfg.look?.sidebarWidth, window.innerWidth);
  const saveSide = (r: boolean, w: number) => {
    void saveCfg({ look: { ...DEFAULT_LOOK, ...cfg.look, sidebarRail: r, sidebarWidth: cleanSideWidth(w) } }).finally(() => setSideLive(null));
  };
  /** Dragging the folder panel's right edge: the width follows the mouse; narrower than SIDE_SNAP = compact. */
  const sideDragStart = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const handle = e.currentTarget;
    try {
      handle.setPointerCapture(e.pointerId);
    } catch {
      // (Still works while the mouse stays over the edge.)
    }
    const x0 = e.clientX;
    const w0 = rail ? SIDE_RAIL : sideW;
    let last = { rail, width: sideW };
    let x = x0;
    let raf = 0;
    let moved = false;
    const apply = () => {
      raf = 0;
      const d = sideDrag(w0 + x - x0, window.innerWidth);
      const next = d.rail ? { rail: true, width: last.width } : { rail: false, width: d.width };
      // (Straight onto the page, once a frame: the panel follows the mouse without drawing the library again.)
      if (!next.rail) sideCol.current?.style.setProperty('--side-w', `${next.width}px`);
      if (next.rail !== last.rail) setSideLive(next);
      last = next;
    };
    const move = (ev: PointerEvent) => {
      x = ev.clientX;
      if (Math.abs(x - x0) > 2) moved = true;
      if (moved && !raf) raf = requestAnimationFrame(apply);
    };
    const end = () => {
      handle.removeEventListener('pointermove', move);
      handle.removeEventListener('pointerup', end);
      handle.removeEventListener('pointercancel', end);
      handle.removeEventListener('lostpointercapture', end);
      handle.classList.remove('dragging');
      document.body.classList.remove('side-resizing');
      if (raf) {
        cancelAnimationFrame(raf);
        apply();
      }
      if (!moved) {
        setSideLive(null);
        return;
      }
      setSideLive(last);
      saveSide(last.rail, last.width);
    };
    setSideLive(last);
    handle.classList.add('dragging');
    document.body.classList.add('side-resizing');
    handle.addEventListener('pointermove', move);
    handle.addEventListener('pointerup', end);
    handle.addEventListener('pointercancel', end);
    handle.addEventListener('lostpointercapture', end);
  };
  const sideResizeKeys = (e: React.KeyboardEvent<HTMLDivElement>) => {
    e.stopPropagation();
    if (e.key === 'Enter' || e.key === 'Home') {
      e.preventDefault();
      saveSide(false, SIDE_DEFAULT);
    } else if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
      e.preventDefault();
      const d = sideStep(rail, sideW, e.key === 'ArrowLeft' ? -1 : 1, window.innerWidth);
      const next = d.rail ? { rail: true, width: sideW } : { rail: false, width: d.width };
      setSideLive(next);
      saveSide(next.rail, next.width);
    }
  };
  const sideSortInfo = FOLDER_SORTS.find((o) => o.id === sideSort) ?? FOLDER_SORTS[0];
  /** The sidebar's sort button: a small menu (works in the narrow sidebar too). */
  const sideSortButton = (cls: string) => (
    <button type="button" className={cls} aria-label={`Sort folders: ${sideSortInfo.label}`} aria-haspopup="menu"
      title={`Sort the folders: ${sideSortInfo.label}`}
      onClick={(e) => {
        const r = e.currentTarget.getBoundingClientRect();
        setCtx({ x: rail ? r.right + 6 : r.left, y: rail ? r.top : r.bottom + 4, title: 'Sort folders',
          items: FOLDER_SORTS.map((o) => ({ label: o.label, hint: o.hint, checked: o.id === sideSort, onSelect: () => (o.id === sideSort ? setResort((r) => r + 1) : fprefs.setSide(o.id)) })) });
      }}>
      <SortIcon size={13} />{!rail && sideSort !== 'own' && <span>{sideSortInfo.short}</span>}
    </button>
  );
  const sideView = (v: LibView, label: string, many?: number, icon?: React.ReactNode, onClick?: () => void) => {
    const on = !onClick && v.kind === view.kind && (v.kind !== 'folder' || (view.kind === 'folder' && view.id === v.id))
      && !(view.kind === 'timeline' && view.person != null);
    return (
      <button type="button" className={`side-row${on ? ' on' : ''}`} onClick={onClick ?? (() => setView(v))} title={rail ? label : undefined} aria-label={label} {...(onClick ? {} : middleView(v))}>
        {icon}{!rail && label}
        {!rail && many != null && many > 0 && <span className="count">{count(many)}</span>}
      </button>
    );
  };
  // The folder rows and cards are memoised (folderacts.ts): one set of handlers, and a store that tells each row whether it is selected.
  const folderActs = useFolderActs({
    click: folderClick, open: (f) => openFolder(f.id), context: folderContext, drag: startFolderDrag, middle: folderMiddle, menu: folderMenu,
    fold: (id) => setCollapsed((was) => {
      const n = new Set(was);
      if (!n.delete(id)) n.add(id);
      return n;
    }),
  });
  const folderSel = useMemo(() => new MemberStore(), []);
  useLayoutEffect(() => void folderSel.set(selFolders), [folderSel, selFolders]);
  const cutFolders = useMemo(() => (clipboard?.mode === 'cut' && clipboard.folders.length ? new Set(clipboard.folders) : undefined), [clipboard]);

  // The grid's handlers never change (useEvent), so the grid (memoised) draws again
  // only when what it shows changes, not on every redraw of the library around it.
  const gridQuickLook = useEvent((it: Item) => setQuick(it.id));
  const gridSelect = useEvent((sel: Set<number>, a: number | null, additive: boolean) => {
    setSelected(sel);
    setAnchor(a);
    if (a != null) setCursor(a);
    if (!additive) setSelFolders(new Set());
  });
  const gridOpen = useEvent((it: Item) => playItems(false, it.id));
  const gridContext = useEvent((e: React.MouseEvent, it: Item) => itemContext(e, it));
  const gridDragStart = useEvent((e: React.PointerEvent, ids: number[]) => dragOut(e, ids, []));
  const gridDrop = useEvent((ids: number[], target: string) => void moveItems(ids, targetFolder(target)).catch((e) => setError(errText(e))));
  const folderNames = useMemo(() => new Map(folders.map((f) => [f.id, f.name])), [folders]);
  const personName = useCallback((id: number) => folderNames.get(id), [folderNames]);
  const dimmed = useMemo(() => (clipboard?.mode === 'cut' ? new Set(clipboard.ids) : undefined), [clipboard]);
  const minimapSort = timeline || inTrash || view.kind === 'similar' ? null : sort;
  const sortLabel = timeline ? (sort === 'oldest' ? 'Oldest first' : 'Newest first') : labelOf(view, sort);
  const gridMinimapLabel = useMemo(() => minimapLabel(minimapSort), [minimapSort]);

  // The folder being opened, from the full folder list (known at once), so the title and the
  // breadcrumb never show the previous folder's while the new one loads.
  const headFolder = view.kind === 'folder' && view.id != null ? folders.find((f) => f.id === view.id) ?? folder : null;
  // Arrow keys in the sidebar: ↑/↓ move between rows, → unfolds, ← folds (or goes to the parent row).
  const sideKeys = (e: React.KeyboardEvent<HTMLDivElement>) => {
    if (e.altKey || e.ctrlKey || e.metaKey || !e.key.startsWith('Arrow')) return;
    const t = e.target as HTMLElement;
    const btn = t.closest<HTMLElement>('.side-row > .tree-name, button.side-row');
    if (!btn) return;
    const rows = [...e.currentTarget.querySelectorAll<HTMLElement>('.side-row > .tree-name, button.side-row')];
    const i = rows.indexOf(btn);
    const row = btn.closest<HTMLElement>('[data-order]');
    const id = row ? Number(row.dataset.order) : NaN;
    const f = Number.isFinite(id) ? folders.find((x) => x.id === id) : undefined;
    e.preventDefault();
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      rows[Math.max(0, Math.min(rows.length - 1, i + (e.key === 'ArrowDown' ? 1 : -1)))]?.focus();
    } else if (f && e.key === 'ArrowRight' && f.subfolders > 0 && collapsed.has(f.id)) {
      setCollapsed((c) => { const n = new Set(c); n.delete(f.id); return n; });
    } else if (f && e.key === 'ArrowLeft') {
      if (f.subfolders > 0 && !collapsed.has(f.id)) setCollapsed((c) => new Set(c).add(f.id));
      else if (f.parentId != null) e.currentTarget.querySelector<HTMLElement>(`[data-order="${f.parentId}"] > .tree-name`)?.focus();
    }
  };
  /** A statistics tile or row was clicked: open what it counts. */
  const statsGo = (to: StatsGo) => {
    if (to === 'tags') return setDialog({ t: 'tags' });
    if (to === 'folders' || to === 'favourites' || to === 'trash' || to === 'viewed') return setView({ kind: to });
    // Everything: largest first (for this visit), of one type, or what was never opened.
    setVisit(to === 'largest' ? { key: prefsKey({ kind: 'all' }), sort: 'largest' } : null);
    setView(withFilter({ kind: 'all' }, typeof to === 'object' ? { kinds: [to.kind as Kind] } : to === 'never' ? { opened: false } : undefined));
  };
  /** The search box: another search, or none left (back to the folder it was in). */
  const searchFor = (v: SearchValue) => {
    if (!v.tags.length && !v.names.length && !v.people.length) return setView(v.within != null ? { kind: 'folder', id: v.within } : { kind: 'folders' });
    void noteSearch(v);
    // Searching on from a page keeps its filter.
    const from = view.kind === 'search' || (view.kind === 'folder' && v.within != null && view.id === v.within) ? view.filter : undefined;
    setView(withFilter({ kind: 'search', tags: v.tags, names: v.names, people: v.people, ...(v.within != null ? { within: v.within } : {}) }, from));
  };
  // The sidebar follows the folder you're in: its parents unfold and its row scrolls into view.
  const followId = headFolder?.id ?? null;
  useEffect(() => {
    if (followId == null) return;
    const f = folders.find((x) => x.id === followId);
    if (!f) return;
    const up = f.path.map((c) => c.id).filter((id) => id !== followId);
    if (up.some((id) => collapsed.has(id))) {
      setCollapsed((c) => {
        const n = new Set(c);
        for (const id of up) n.delete(id);
        return n;
      });
    }
    const t = setTimeout(() => {
      const row = document.querySelector<HTMLElement>(`.side-col [data-order="${followId}"]`);
      row?.scrollIntoView({ block: 'nearest' });
    }, 60);
    return () => clearTimeout(t);
  }, [followId]); // eslint-disable-line react-hooks/exhaustive-deps
  /** A view is loading and nothing of it is known yet: what still shows is dimmed. */
  const switching = loading && loadedFor.current !== viewK && loadedPage.current !== viewKey(bare(view));
  const heading = view.kind === 'search' ? `Search: ${searchTitle({ ...view, people: view.people ?? [] }, folders)}`
    : view.kind === 'timeline' && view.person != null ? `${folders.find((f) => f.id === view.person)?.name ?? 'Person'} · timeline`
    : viewTitle(view, headFolder);
  const showNote = !!note;
  return (
    <div className={`library${frozen ? ' frozen' : ''}${covered ? ' covered' : ''}`} ref={root} inert={frozen} aria-hidden={frozen || undefined}>
      <header className="lib-top" ref={header} onContextMenu={(e) => {
        if ((e.target as HTMLElement).closest('input, .search')) return;
        e.preventDefault();
        setCtx({ x: e.clientX, y: e.clientY, title: 'Top bar', items: [
          { label: topEdit ? 'Done customising' : 'Customise top bar…', onSelect: () => setTopEdit(!topEdit) },
          { label: 'Reset top bar', disabled: !savedTop.length, onSelect: () => setTopOrder([]) },
        ] });
      }}>
        <div className="brand">
          <LockIcon size={18} />
          <span>{s.name}</span>
        </div>
        <SearchBar tags={tags} folders={folders} value={view.kind === 'search' ? { ...view, people: view.people ?? [] } : NO_SEARCH}
          onChange={searchFor} here={view.kind === 'folder' ? view.id : null} seek={seek}
          onOpenFolder={openFolder}
          onEscape={() => {
            if (view.kind === 'search') {
              // (Out of the search, also when a filter made it several steps.)
              if (!history.back((v) => v.kind === 'search')) setView({ kind: 'folders' });
            }
          }} />
        <nav className={`row topbar${topEdit ? ' editing' : ''}`} style={{ gap: 8 }}>
          {topOrder.map((k) => {
            const b = topButtons[k];
            if (!b) return null;
            return topEdit ? (
              <span key={k} className="tb-item" draggable onDragStart={(e) => e.dataTransfer.setData('text/plain', k)}
                onDragOver={(e) => e.preventDefault()} onDrop={(e) => { e.preventDefault(); moveTop(e.dataTransfer.getData('text/plain'), k); }}>
                <span className="tb-inner" aria-hidden="true">{b.node}</span>
                {k !== 'settings' && <button type="button" className="tb-x" aria-label={`Hide ${b.label}`} onClick={() => setTopOrder(topOrder.filter((x) => x !== k))}>×</button>}
              </span>
            ) : <span key={k} className="tb-slot">{b.node}</span>;
          })}
        </nav>
      </header>
      {topEdit && (
        <div className="tb-tray" role="toolbar" aria-label="Hidden top bar buttons">
          <span className="faint">Drag buttons to reorder them · × hides one · hidden buttons:</span>
          {hiddenTop.map((k) => (
            <button key={k} type="button" className="btn btn-sm" draggable onDragStart={(e) => e.dataTransfer.setData('text/plain', k)}
              onClick={() => setTopOrder([...topOrder.filter((x) => x !== 'settings' && x !== 'lock'), k, ...topOrder.filter((x) => x === 'settings' || x === 'lock')])}>+ {topButtons[k].label}</button>
          ))}
          {!hiddenTop.length && <span className="faint">none</span>}
          <span style={{ marginLeft: 'auto' }} />
          <button type="button" className="btn btn-sm" onClick={() => setTopOrder([])}>Reset</button>
          <button type="button" className="btn btn-sm btn-primary" onClick={() => setTopEdit(false)}>Done</button>
        </div>
      )}

      <div className="lib-body">
        <div className="side-col" ref={sideCol} style={{ '--side-w': `${sideW}px` } as React.CSSProperties} onKeyDown={sideKeys} onPointerDown={() => { sideZone.current = true; }}>
        <aside className={`side${rail ? ' rail' : ''}`} aria-label="Library" ref={side}>
          <button type="button" className="side-row faint rail-toggle" title={rail ? 'Show names (wider sidebar)' : 'Compact sidebar: icons and folder pictures only'}
            aria-label={rail ? 'Wider sidebar' : 'Compact sidebar'} onClick={() => saveCfg({ look: { ...DEFAULT_LOOK, ...cfg.look, sidebarRail: !rail } })}>
            <RailIcon size={15} open={rail} />{!rail && <span className="faint" style={{ fontSize: 12 }}>Compact</span>}
          </button>
          {sideView({ kind: 'folders' }, 'All folders', folders.length, <FolderIcon size={rail ? 16 : 14} />)}
          {sideView({ kind: 'all' }, 'All media', s.items, <ImagesIcon size={rail ? 16 : 14} />)}
          {sideView({ kind: 'favourites' }, 'Favourites', undefined, <HeartIcon size={rail ? 16 : 14} />)}
          {sideView({ kind: 'recent' }, 'Recently added', undefined, <ImportIcon size={rail ? 16 : 14} />)}
          {sideView({ kind: 'viewed' }, 'Recently viewed', undefined, <EyeIcon size={rail ? 16 : 14} />)}
          {sideView({ kind: 'continue' }, 'Continue watching', undefined, <PlayIcon size={rail ? 16 : 13} />)}
          {sideView({ kind: 'timeline' }, 'Timeline', undefined, <ClockIcon size={rail ? 16 : 14} />)}
          {sideView({ kind: 'memories' }, 'Memories', undefined, <SparkleIcon size={rail ? 16 : 14} />)}
          {sideView({ kind: 'folders' }, 'Discovery river', undefined, <RiverIcon size={rail ? 16 : 14} />, () => openVaultRiver((text) => setNote({ text, at: 0 })))}
          {sideView({ kind: 'people' }, 'People', undefined, <FaceIcon size={rail ? 16 : 14} />)}
          {sideView({ kind: 'lookalikes', folder: null }, 'Look-alikes', undefined, <TwinIcon size={rail ? 16 : 14} />)}
          {sideView({ kind: 'folders' }, 'Tags', undefined, <TagIcon size={rail ? 16 : 14} />, () => setDialog({ t: 'tags' }))}
          {rail && (
            <div className="rail-folders">
              {sideSortButton(`rail-sort${sideSort !== 'own' ? ' on' : ''}`)}
              <RailFolders folders={tree} openId={openedId} selected={folderSel} acts={folderActs} />
            </div>
          )}
          {!rail && <>
          {pinned.length > 0 && <div className="side-head"><PinIcon size={11} /> Pinned</div>}
          <PinnedFolders folders={pinned} openId={openedId} selected={folderSel} acts={folderActs} />
          <div className="side-head side-head-row">Folders {sideSortButton(`side-sort${sideSort !== 'own' ? ' on' : ''}`)}</div>
          <button type="button" data-drop="folder:top" className={`side-row${view.kind === 'folder' && view.id === null ? ' on' : ''}`}
            onClick={() => openFolder(null)} {...middleView({ kind: 'folder', id: null })}>
            <FolderIcon size={15} /> {NO_FOLDER}
            {loose > 0 && <span className="count">{count(loose)}</span>}
          </button>
          <TreeFolders folders={visibleTree} openId={openedId} cut={cutFolders} folded={collapsed} selected={folderSel} acts={folderActs} />
          <button type="button" className="side-row faint" onClick={() => setDialog({ t: 'newFolder', parent: view.kind === 'folder' ? view.id : null })}>
            <PlusIcon size={14} /> New folder
          </button>
          </>}
          <div className="side-spacer" />
          {sideView({ kind: 'trash' }, 'Trash', undefined, <TrashIcon size={rail ? 16 : 14} />)}
        </aside>
        {/* Its own strip under the folder list, so it never covers a folder. */}
        <div className={`side-foot${rail ? ' rail' : ''}`}>
        </div>
        <div className="side-resize" role="separator" aria-orientation="vertical" tabIndex={0}
          aria-label="Folder panel width" aria-valuemin={SIDE_RAIL} aria-valuemax={SIDE_MAX} aria-valuenow={rail ? SIDE_RAIL : sideW}
          aria-valuetext={rail ? 'Compact' : `${sideW} pixels`}
          title="Drag to resize the folder panel (all the way narrow: compact). Double-click: back to the usual width."
          onPointerDown={sideDragStart} onDoubleClick={() => saveSide(false, SIDE_DEFAULT)} onKeyDown={sideResizeKeys} />
        </div>

        <main className={`lib-main${switching ? ' switching' : ''}`} ref={scroller} onPointerDown={(e) => { sideZone.current = false; rubberBand(e); }} data-drop-files={view.kind === 'folder' ? `folder:${view.id ?? 'top'}` : inTrash ? undefined : 'folder:top'}>
          {login && <LoginBanner login={login} onClose={() => setLogin(null)} />}
          {s.restoredFromBackup && (
            <div className="notice">The library database was damaged, so the most recent backup was used. Recent changes may be missing.</div>
          )}
          {storage && storage.looseObjects > 0 && !storageJob && (
            <div className="info row-between">
              <span>
                This vault keeps every item and thumbnail as a separate file ({count(storage.files)} files).
                Tidying them into a few large files makes backups much easier. Your files stay encrypted, and nothing is
                deleted until the copies are checked.
              </span>
              <button type="button" className="btn btn-sm btn-primary" onClick={() => api.storageTask('convert').catch((e) => setError(String(e)))}>
                Tidy now
              </button>
            </div>
          )}
          {resume && (
            <div className="info row-between" role="status">
              <span>Continue where you left off: <b>{resume.view.kind === 'folder' ? (resume.view.id == null ? NO_FOLDER : folders.find((f) => f.id === (resume.view as { id: number }).id)?.name ?? 'a folder') : viewTitle(resume.view, null)}</b></span>
              <span className="row" style={{ gap: 12 }}>
                <button type="button" className="btn btn-sm btn-primary" onClick={() => {
                  setView(resume.view);
                  if (resume.item != null) showItem(resume.item);
                  setResume(null);
                }}>Go there</button>
                <button type="button" className="link" onClick={() => setResume(null)}>Dismiss</button>
              </span>
            </div>
          )}
          {showBanner && banner && folder && (
            <FolderBannerView banner={banner} title={<><FolderMark f={folder} />{heading}</>} note={folder.note} preview={preview} scroller={scroller}
              editing={bannerEdit} onReposition={() => setBannerEditOf(banner.media)} onChange={() => setDialog({ t: 'banner', folder })} onRemove={() => removeBanner(folder)}
              onEditDone={(y) => {
                setBannerEditOf(null);
                if (y != null && Math.abs(y - banner.y) > 0.001) {
                  const was = banner.y;
                  api.setBanner(folder.id, banner.media, y).then(() => {
                    pushUndo('Banner moved', () => api.setBanner(folder.id, banner.media, was).then(reloadBanner), () => api.setBanner(folder.id, banner.media, y).then(reloadBanner));
                    reloadBanner();
                  }, (err) => setError(errText(err)));
                }
              }} />
          )}
          <div className="lib-head">
            <div role="group" aria-label="History" className="row" style={{ gap: 4 }}>
              <button type="button" className="btn btn-icon btn-sm ghost" aria-label="Back" title="Back (Alt+← or Backspace)" disabled={!history.canBack}
                onClick={() => history.back()}><ArrowIcon dir="left" /></button>
              <button type="button" className="btn btn-icon btn-sm ghost" aria-label="Forward" title="Forward (Alt+→)" disabled={!history.canForward}
                onClick={() => history.forward()}><ArrowIcon dir="right" /></button>
            </div>
            {view.kind === 'folder' && (
              <span className="crumbs">
                <button type="button" className="link" data-drop="folder:top" onClick={() => setView({ kind: 'folders' })} {...middleView({ kind: 'folders' })}>All folders</button>
                <button type="button" className="crumb-jump" aria-label="Main folders" title="Jump to another folder at this level" onClick={(e) => crumbJump(e, null)}>›</button>
                {headFolder?.path.map((c) => (
                  <span key={c.id}>
                    <button type="button" className="link" data-drop={`folder:${c.id}`} onClick={() => openFolder(c.id)} {...middleView({ kind: 'folder', id: c.id })}>{c.name}</button>
                    <button type="button" className="crumb-jump" aria-label={`Folders in ${c.name}`} title="Jump to another folder at this level" onClick={(e) => crumbJump(e, c.id)}>›</button>
                  </span>
                ))}
              </span>
            )}
            {/* With a banner, the name and note are shown on it. */}
            {!showBanner && <h1>{folder && <FolderMark f={folder} />}{heading}</h1>}
            {!showBanner && folder?.note && <span className="folder-note" title={folder.note}><NoteIcon size={13} /> {folder.note}</span>}
            {folder?.person && view.kind === 'folder' && <PersonAlso folder={folder} onShowAll={() => setView({ kind: 'timeline', person: folder.id })} />}
            <span className="faint">
              {view.kind === 'folders' ? `${cards.length} folders`
                : view.kind === 'stats' || view.kind === 'people' || looks || view.kind === 'memories' ? ''
                : inTrash && trash ? (trash.totalItems ? `${plural(trash.totalItems, 'item')} · ${formatBytes(trash.totalBytes)}` : 'empty')
                : `${count(shown.length)}${view.filter && total != null ? ` of ${count(total)}` : ''} items`}
              {loading && ' · loading…'}
            </span>
            {folder && (
              <div className="row" style={{ gap: 6 }}>
                {folder.tags.map((t) => (
                  <span key={t} className="chip">{t}
                    <button type="button" aria-label={`Remove tag ${t}`} onClick={() => act(() => dropFolderTag(folder, t, undefined, did), { around: true })}><CloseIcon size={11} /></button>
                  </span>
                ))}
                <button type="button" className="chip dashed" onClick={() => setDialog({ t: 'folderTag', folder })}>+ tag folder</button>
                <Dropdown className="btn btn-sm" label="Folder ▾" items={() => folderMenu(folder).slice(1)} />
              </div>
            )}
            <div className="row" style={{ marginLeft: 'auto', gap: 8 }}>
              {view.kind === 'folder' && !inTrash && (
                <button type="button" className="btn btn-sm" title="Make a new folder inside this one" onClick={() => setDialog({ t: 'newFolder', parent: view.id })}>
                  <PlusIcon size={14} /> New folder
                </button>
              )}
              {view.kind === 'folders' && folders.length > 0 && (
                <Dropdown title="Sort the folders" label={`${FOLDER_SORTS.find((o) => o.id === cardSort)?.label} ▾`}
                  items={FOLDER_SORTS.map((o) => ({ label: o.label, checked: o.id === cardSort, onSelect: () => (o.id === cardSort ? setResort((r) => r + 1) : setCardSort(o.id)) }))} />
              )}
              {view.kind === 'folders' && (
                <div role="group" aria-label="Show" className="seg">
                  <button type="button" className={!everyFolder ? 'on' : ''} title="Only the folders that aren’t inside another one" onClick={() => setEveryFolder(false)}>Main folders</button>
                  <button type="button" className={everyFolder ? 'on' : ''} onClick={() => setEveryFolder(true)}>Every folder</button>
                </div>
              )}
              {gridView && shown.length > 0 && (
                <button type="button" className="btn btn-sm" title={allSelected ? 'Clear the selection (Esc)' : 'Select everything shown here (Ctrl+A)'}
                  onClick={() => { if (allSelected) { setSelected(new Set()); setSelFolders(new Set()); } else selectAll(); }}>
                  {allSelected ? 'Select none' : 'Select all'}
                </button>
              )}
              {gridView && !inTrash && facePerson != null && (
                <>
                  <button type="button" className="btn btn-sm" title="Their biggest, sharpest faces looking at the camera; pick a cover" onClick={() => openFaceTool('best', facePerson, facePersonName)}>
                    <FaceIcon size={14} /> Best faces
                  </button>
                  <button type="button" className="btn btn-sm" title="Every face, oldest first, lined up by the eyes and played fast" onClick={() => openFaceTool('timelapse', facePerson, facePersonName)}>
                    <PlayIcon size={14} /> Time-lapse
                  </button>
                </>
              )}
              {gridView && !inTrash && (
                <>
                  {shown.length > 0 && ((view.kind === 'folder' && view.id == null) || view.kind === 'recent' || view.kind === 'arrived') && (
                    <button type="button" className="btn btn-sm" title="Go through these one by one and send each to a folder"
                      onClick={() => setDialog({ t: 'quickSort', folder: null, only: view.kind === 'folder' && !view.filter ? undefined : { ids: shown.map((i) => i.id), name: viewTitle(view, null) } })}>
                      <MoveIcon /> Quick sort
                    </button>
                  )}
                  {shown.length > 0 && (
                    <button type="button" className="btn btn-sm" title="See everything here on one sheet" onClick={() => setDialog({ t: 'sheet' })}>
                      <SheetIcon /> Contact sheet
                    </button>
                  )}
                  {/* A search, a tag, Favourites… (folders have it in their right-click menu). */}
                  {shown.length > 0 && view.kind !== 'folder' && (
                    <button type="button" className="btn btn-sm" title="Discovery river: everything shown here floats past" aria-label="Discovery river of everything shown here"
                      onClick={() => openRiver(viewTitle(view, folder), 'Discovery river', shown, (text) => setNote({ text, at: 0 }))}>
                      <RiverIcon /> River
                    </button>
                  )}
                  {canFilter(view) && !faceWall && <FilterButton filter={view.filter} page={view.kind} shown={shown.length} total={view.filter ? total : null} onChange={setFilter} />}
                  {/* Sort, layout and size in one menu. */}
                  <Dropdown label="View ▾" title={`${sortLabel} · ${faceWall ? 'face wall' : scrollMode ? 'scroll' : shape ? 'true shape' : 'tiles'}${!scrollMode && !faceWall ? ` · ${cols} per row` : ''}`}
                    items={() => [
                      ...(view.kind !== 'similar' ? [group(`Sort: ${sortLabel.toLowerCase()}`, [
                        ...sortsFor(view, shown, sort).map((o) => ({ label: o.label, sepBefore: o.sepBefore, checked: o.id === sort, onSelect: () => setSort(o.id) })),
                        // Inside a folder the same menu sorts its subfolder cards.
                        ...(view.kind === 'folder' && cards.length > 0 ? FOLDER_SORTS.map((o, k) => ({
                          label: `Folders: ${o.label.charAt(0).toLowerCase()}${o.label.slice(1)}`, sepBefore: k === 0, checked: o.id === cardSort, onSelect: () => (o.id === cardSort ? setResort((r) => r + 1) : setCardSort(o.id)),
                        })) : []),
                      ])] : []),
                      { label: 'Tiles', hint: 'edges cropped', sepBefore: true, checked: !shape && !scrollMode && !faceWall, onSelect: () => { setFaceWallFor(null); setScrollMode(false); saveCfg({ gridShape: false }); } },
                      { label: 'True shape', hint: 'nothing cropped', checked: shape && !scrollMode && !faceWall, onSelect: () => { setFaceWallFor(null); setScrollMode(false); saveCfg({ gridShape: true }); } },
                      { label: 'Scroll mode', hint: 'one long column', checked: scrollMode && !faceWall, onSelect: () => { setFaceWallFor(null); setScrollMode(!scrollMode); } },
                      ...(facePerson != null ? [{ label: 'Face wall', hint: 'their face from every photo', checked: faceWall, onSelect: () => setFaceWallFor(faceWall ? null : facePerson) }] : []),
                      ...(!scrollMode && !faceWall ? [group(`Size: ${cols} per row`, [2, 3, 4, 5, 6, 7, 8, 10, 12].map((n) => ({ label: `${n} per row`, checked: n === cols, onSelect: () => setCols(n) })),
                        { sepBefore: true, hint: 'Ctrl + wheel' })] : []),
                    ]} />
                </>
              )}
              {view.kind === 'trash' && view.folder != null && (
                <>
                  <button type="button" className="btn btn-sm" onClick={() => setView({ kind: 'trash' })}>← Trash</button>
                  <button type="button" className="btn btn-sm" onClick={() => void restoreFolder(view.folder!, view.name ?? 'Folder')}>
                    <RestoreIcon /> Restore the folder
                  </button>
                </>
              )}
              {inTrash && view.folder == null && trash && (trash.totalItems > 0 || trash.folders.length > 0) && (
                <button type="button" className="btn btn-sm btn-danger" onClick={() => setDialog({ t: 'emptyTrash' })}><TrashIcon /> Empty trash</button>
              )}
              {/* In item views the size is in View ▾ (and Ctrl + wheel). */}
              {view.kind === 'folders' && (
                <>
                  <label className="faint" htmlFor="tile-size" style={{ fontSize: 12 }} title="Ctrl + mouse wheel changes this too">Size · {cardsPer} per row</label>
                  <input id="tile-size" type="range" min={2} max={12} step={1} value={cols} style={{ direction: 'rtl' }}
                    title={`${cardsPer} per row — Ctrl + mouse wheel changes this too`} onChange={(e) => setCols(Number(e.target.value))} />
                </>
              )}
            </div>
            {gridView && <FilterChips filter={view.filter} onChange={setFilter} />}
          </div>

          {view.kind === 'viewed' && <ViewedLine any={!!(total ?? items.length)} onForget={clearViewed} />}
          {view.kind === 'people' && (
            <PeopleView folders={folders} onChanged={() => { void reload({ quiet: true }); nav.refresh().catch(() => {}); }} onOpenItem={(it) => openInFolder(it, true)} onTimeline={(id) => setView({ kind: 'timeline', person: id })}
              onOpenTab={tabs ? (v) => tabs.open(v) : undefined} onOpenFolder={(id) => setView({ kind: 'folder', id })} />
          )}

          {view.kind === 'memories' && (
            <MemoriesView folders={folders} onPlay={(m: Memory) => nav.go({
              name: 'viewer', items: m.items.map(fromItem), title: m.title, auto: true, back: view, kenBurns: true, titleCard: { title: m.title, subtitle: m.subtitle },
            })} />
          )}
          {view.kind === 'lookalikes' && (
            <LookAlikes folder={view.folder} folderName={folders.find((f) => f.id === view.folder)?.name ?? null} only={view.only} onlyLabel={view.onlyLabel}
              tick={lookTick} here={items} marked={selected} setMarked={setSelected}
              onGroups={(g) => { lookGroups.current = g; setItems(g.flat()); }} folderNameOf={personName}
              onOpen={(g, id) => playList(g, false, id, 'Look-alikes')}
              onAllFolders={() => setView({ kind: 'lookalikes', folder: null })} />
          )}

          {view.kind === 'stats' && (
            <StatsView onOpenFolder={(id) => openFolder(id)} onOpenItem={(it, list) => playList(list, false, it.id, 'Most viewed')} onGo={statsGo} />
          )}

          {inTrash && (
            <p className="faint" style={{ margin: '0 0 12px', fontSize: 13 }}>
              {view.folder != null ? 'What was deleted with this folder. Select what you want back and press Restore: it comes back without the folder, or restore the folder with everything in it.'
                : 'Deleted things stay here for 30 days, then they are removed for good. Restore puts them back where they were. Click a folder to look inside.'}
            </p>
          )}
          {inTrash && trash && trash.folders.length > 0 && (
            <div className="fgrid" style={{ gridTemplateColumns: `repeat(${cardsPer}, minmax(0, 1fr))` }}>
              {trash.folders.map((f) => (
                <div key={f.id} className="fcard trashed">
                  <div className="fcover" role="button" tabIndex={0} style={{ cursor: 'pointer' }} title="Look inside" aria-label={`Look inside “${f.name}”`} onClick={() => setView({ kind: 'trash', folder: f.id, name: f.name })}
                    onKeyDown={(e) => { if (e.key === 'Enter') { e.preventDefault(); e.stopPropagation(); setView({ kind: 'trash', folder: f.id, name: f.name }); } }}>
                    {f.cover ? <img src={thumbUrl(f.cover)} alt="" draggable={false} /> : <FolderIcon size={40} />}
                  </div>
                  <div className="fmeta" style={{ flexDirection: 'column', alignItems: 'stretch', gap: 6 }}>
                    <div style={{ minWidth: 0 }}>
                      <div className="fname ellipsis">{f.name}</div>
                      <div className="faint ellipsis" style={{ fontSize: 12 }}>
                        {plural(f.items, 'item')} · {formatBytes(f.bytes)} · was {inPlace(f.location)} · deleted {new Date(f.deletedAt).toLocaleDateString()}
                      </div>
                    </div>
                    <div className="row" style={{ gap: 6 }}>
                      <button type="button" className="btn btn-sm" onClick={() => restoreFolder(f.id, f.name)}><RestoreIcon /> Restore</button>
                      <button type="button" className="btn btn-sm btn-danger" onClick={() => setDialog({ t: 'forever', ids: [], folder: f.id, what: `“${f.name}” and ${plural(f.items, 'item')} in it` })}>
                        Delete for good
                      </button>
                    </div>
                  </div>
                </div>
              ))}
            </div>
          )}

          {!inTrash && cards.length > 0 && (
            <FolderCards folders={cards} per={cardsPer} path={view.kind === 'folders' && everyFolder} preview={covered ? 'off' : preview}
              whole={!!cfg.wholeOnHover} selected={folderSel} acts={folderActs} />
          )}

          {faceWall && facePerson != null ? (
            <FaceWall person={facePerson} name={facePersonName} onOpen={async (id) => {
              // Like clicking a tile; a face from elsewhere opens among every photo of them.
              const list = shown.some((i) => i.id === id) ? shown : await api.queryItems({ people: [facePerson] }).catch(() => shown);
              playList(list, false, id);
            }} onContext={(e, id) => {
              // The photo's own menu, the same as on its tile (mediaActions).
              const at = { x: e.clientX, y: e.clientY };
              itemMenuRef.current(id, []).then((menuItems) => menuItems.length && setCtx({ ...at, title: itemById(id)?.name ?? known.current.get(id)?.name ?? 'Photo', items: menuItems }));
            }} />
          ) : gridView && (
            shown.length ? (
              <div className={scrollMode ? 'scroll-mode' : 'grid-mode'}>
              <MediaGrid items={shown} columns={scrollMode ? 1 : cols} cursor={cursor} onCursor={setCursor} onQuickLook={gridQuickLook} hitTest={gridHit}
                keyboard={quick == null && !dialog && !ctx && !asleep && !switching && !(selected.size === 0 && selFolders.size === 1 && cards.some((c) => selFolders.has(c.id)))} reveal={revealHere && loadedView === viewK && revealedN !== revealHere.n ? revealHere : null} onRevealed={onRevealed} selected={selected} anchor={anchor} scroller={scroller}
                onSelect={gridSelect}
                onOpen={gridOpen}
                onContext={gridContext}
                preview={inTrash || covered ? 'off' : scrollMode ? 'all' : preview}
                wholeOnHover={!!cfg.wholeOnHover && !scrollMode}
                previewQuality={cfg.previewQuality ?? 'auto'}
                layout={shape || scrollMode ? 'shape' : 'grid'}
                groups={groups}
                hoverInfo={look.hoverInfo && !scrollMode}
                faces={gridFaces} faceBoxes={faceBoxesOn} faceCrop={look.faceCrop}
                personName={personName}
                dimmed={dimmed}
                onDragStart={inTrash ? undefined : gridDragStart}
                gap={look.tileGap}
                minimap={look.minimap !== false} minimapLabel={gridMinimapLabel}
                onDropOnFolder={inTrash ? undefined : gridDrop} />
              </div>
            ) : !loading && !(inTrash && trash?.folders.length) && (
              <EmptyPage view={view} hidden={total} onShowAll={() => setFilter(undefined)}
                onEverywhere={view.kind === 'search' && view.within != null ? () => searchFor({ ...view, within: undefined }) : undefined} />
            )
          )}
          {view.kind === 'folders' && !folders.length && !loading && (
            <div className="dropzone">
              <ImportIcon size={28} />
              <b>Your vault is empty</b>
              <span className="muted">Drag any files, folders or archives (.7z, .zip) here, or use Import. Folders and archives keep their structure; music plays here, other files are kept and exported.</span>
              <button type="button" className="btn" onClick={() => setDialog({ t: 'newFolder', parent: null })}><PlusIcon /> New folder</button>
            </div>
          )}
        </main>
      </div>

      {selectionBar()}

      {noteSlot && !covered && createPortal(<div className="notes-lib" onPointerEnter={() => setNoteHover(true)} onPointerLeave={() => setNoteHover(false)}>
      {showNote && note && (
        <div className="undo-toast" role="status">
          <span className="ellipsis">{note.text}</span>
          {note.at !== 0 && undoTop && (undoTop.label === note.text || note.text === redoText({ label: undoTop.label, done: true })) && (
            <button type="button" className="btn btn-sm" onClick={() => (sortSteps.current ? sortSteps.current.undo() : void undo())}><UndoIcon /> Undo <kbd>Ctrl+Z</kbd></button>
          )}
          {note.undone && redoTop && (
            <button type="button" className="btn btn-sm" onClick={() => (sortSteps.current ? sortSteps.current.redo() : void redo())}>Do it again <kbd>Ctrl+Y</kbd></button>
          )}
          <button type="button" className="link" aria-label="Dismiss" onClick={() => setNote(null)}><CloseIcon size={12} /></button>
        </div>
      )}
      {(reports.length > 0 || storageMsg || taskCards) && (
        <section className="imports" aria-label="Import progress">
          <TaskCards paused={noteHover} />
          {storageMsg && (
            <div className="icard">
              <div className="row-between">
                <b>{storageMsg.ok ? 'Done' : 'Stopped'}</b>
                <button type="button" className="link" onClick={() => setStorageMsg(null)}>Dismiss</button>
              </div>
              <span style={{ fontSize: 13 }}>{storageMsg.message}</span>
            </div>
          )}
          {reports.map((r) => (
            <ImportSummary key={r.job} r={r} where={r.folder != null ? folders.find((f) => f.id === r.folder)?.name ?? null : null} onClose={() => setReports((rs) => rs.filter((x) => x.job !== r.job))} />
          ))}
        </section>
      )}
      {pick && !dialog && (
        <TodaysPickCard item={pick} onClose={dismissPick} onOpen={() => { dismissPick(); openInFolder(pick); }} />
      )}
      <FaceSortOffer did={did} onChanged={() => { void reload({ quiet: true }); nav.refresh().catch(() => {}); }} />
      </div>, noteSlot)}

      {quick != null && (
        <QuickLook items={shown} id={quick} isNow={(id) => quickNow.current === id} onClose={() => setQuick(null)}
          onMove={quickOn}
          onOpen={(it) => { setQuick(null); playItems(false, it.id); }}
          onShowFolder={view.kind === 'folder' ? undefined : (it) => { setQuick(null); showInFolder(it); }}
          onFavourite={view.kind === 'trash' ? undefined : (it) => void setFav([it.id], !it.favourite)}
          onDelete={view.kind === 'trash' ? undefined : (it, next) => {
            // The next one shows straight away; back to this one if it didn't go (cancelled, or failed).
            quickOn(next?.id ?? null);
            trashRef.current(it.id, () => {}).then((ok) => { if (!ok) quickOn(it.id); }, () => quickOn(it.id));
          }}
          onTags={view.kind === 'trash' ? undefined : (it) => setDialog({ t: 'tagItems', ids: [it.id] })}
          onUndo={() => void undo()} onRedo={() => void redo()} />
      )}

      {dialog?.t === 'newFolder' && (
        <PromptDialog title="New folder" label="Name" confirm="Create" onClose={() => setDialog(null)}
          onSubmit={(name) => newFolder(dialog.parent, name)} />
      )}
      {dialog?.t === 'folderTag' && (
        <TagWindow folder={folders.find((f) => f.id === dialog.folder.id) ?? dialog.folder} did={did} onClose={() => setDialog(null)}
          onChanged={() => tagsChanged()} onUndo={() => void undo()} onRedo={() => void redo()} />
      )}
      {dialog?.t === 'look' && (
        <FolderLookDialog folder={dialog.folder} onClose={() => setDialog(null)} onSave={(c, e) => setLook(dialog.folder, c, e)} />
      )}
      {dialog?.t === 'tagItems' && (
        <TagWindow ids={dialog.ids} name={dialog.ids.length === 1 ? itemById(dialog.ids[0])?.name : undefined} did={did} onClose={() => setDialog(null)}
          onChanged={() => tagsChanged(true)} onUndo={() => void undo()} onRedo={() => void redo()} />
      )}
      {dialog?.t === 'weight' && (
        <PromptDialog title={`How often ${dialog.ids.length === 1 ? 'it comes' : `these ${plural(dialog.ids.length, 'item')} come`} up`} label="1 is as usual, 2 is twice as often, 0 is never" type="number"
          initial={String(dialog.current)} confirm="Set" onClose={() => setDialog(null)}
          hint="Counts when the sort is “Random, some more often” (and in walls and Today's pick)."
          onSubmit={async (v) => {
            const w = Number(v.replace(',', '.'));
            if (!Number.isFinite(w)) throw new Error('Enter a number, e.g. 1, 2.5 or 10.');
            await setWeight(dialog.ids, w);
          }} />
      )}
      {dialog?.t === 'moveItems' && (
        <FolderPicker title={`Move ${dialog.ids.length} item${dialog.ids.length > 1 ? 's' : ''} to…`} folders={folders} confirm="Move" {...pickerExtras([view.kind === 'folder' ? view.id : null])}
          onClose={() => setDialog(null)} onPick={(f) => moveItems(dialog.ids, f)} />
      )}
      {dialog?.t === 'moveFolder' && (
        <FolderPicker title={`Move “${dialog.folder.name}” into…`} folders={folders} exclude={[dialog.folder.id]} confirm="Move" {...pickerExtras([dialog.folder.parentId])}
          onClose={() => setDialog(null)} onPick={(f) => moveFolder(dialog.folder, f)} />
      )}
      {dialog?.t === 'deleteFolder' && dialog.keep && (
        <FolderKeepDialog title={`Move “${dialog.folder.name}” to the trash?`} folders={1} keep={dialog.keep} note={<NamedElsewhere folders={[dialog.folder.id]} />} onClose={() => setDialog(null)}
          onKeep={() => trashFoldersKeeping([dialog.folder])} onDeleteAll={() => trashFolder(dialog.folder)} />
      )}
      {dialog?.t === 'deleteFolder' && !dialog.keep && (
        <ConfirmDialog title={`Move “${dialog.folder.name}” to the trash?`} confirm="Move to trash" danger onClose={() => setDialog(null)}
          waitFor={dialog.checking ? KEEP_WAIT : undefined} onConfirm={() => trashFolder(dialog.folder)}>
          {dialog.unsure && <div className="notice" style={{ marginBottom: 10 }}>{KEEP_UNSURE}</div>}
          The folder, its {dialog.folder.subfolders} subfolder(s) and all {count(dialog.folder.items)} item(s) inside go to the trash.
          You can restore them from there for 30 days, or press Ctrl+Z right away. Your original files outside the vault are not touched.
          <NamedElsewhere folders={[dialog.folder.id]} />
        </ConfirmDialog>
      )}
      {dialog?.t === 'delFaces' && (
        <ConfirmDialog title={`Delete face data in “${dialog.folder.name}”?`} confirm="Delete face data" danger onClose={() => setDialog(null)}
          onConfirm={() => deleteFaceData(dialog.folder)}>
          Every face found in the items of this folder and its subfolders is forgotten, with the names given to them.
          The pictures and videos themselves don't change, and people found elsewhere stay.
          {facesOff.has(dialog.folder.id) ? ' Face search stays off here.' : ' They are scanned again only if you choose "Scan for faces" (or turn face search off here so they never are).'}
        </ConfirmDialog>
      )}
      {dialog?.t === 'delPreviews' && (
        <ConfirmDialog title={`Delete the preview clips in ${dialog.folders.length === 1 ? `“${dialog.folders[0].name}”` : plural(dialog.folders.length, 'folder')}?`}
          confirm="Delete preview clips" danger onClose={() => setDialog(null)}
          onConfirm={() => deletePreviewClips(dialog.folders, previewsAlsoOff)}>
          The small moving previews of the videos in {dialog.folders.length === 1 ? 'this folder' : 'these folders'} and their subfolders are
          deleted to free the space. The videos themselves don't change.
          <label className="check" style={{ marginTop: 10 }}>
            <input type="checkbox" checked={previewsAlsoOff} onChange={(e) => setPreviewsAlsoOff(e.target.checked)} />
            Don't make them again here (otherwise they are made again in the background)
          </label>
        </ConfirmDialog>
      )}
      {dialog?.t === 'delFacesItems' && (
        <ConfirmDialog title={`Delete face data of ${dialog.what}?`} confirm="Delete face data" danger onClose={() => setDialog(null)}
          onConfirm={() => deleteItemFaces(dialog.ids, dialog.what)}>
          Every face found in these is forgotten, with the names given to them.
          The pictures and videos themselves don't change, and people found elsewhere stay.
          They are scanned again only if you choose "Scan for faces".
        </ConfirmDialog>
      )}
      {dialog?.t === 'forever' && (
        <ConfirmDialog title="Delete for good?" confirm="Delete for good" danger onClose={() => setDialog(null)}
          onConfirm={async () => {
            if (dialog.folder != null) await api.deleteFolderForever(dialog.folder);
            else await api.deleteForever(dialog.ids);
            clearRedo();
            setSelected(new Set());
            await reload({ quiet: true });
          }}>
          {dialog.what} will be removed from the vault and can't be brought back.
        </ConfirmDialog>
      )}
      {dialog?.t === 'separate' && (
        <SeparateFaces folder={dialog.folder} items={dialog.items} what={dialog.what} folders={folders} onClose={() => setDialog(null)}
          onScan={async (ids) => { await askFaceScan({ ids }, plural(ids.length, 'item')); }}
          onApply={(items, target, copy) => separate(dialog.folder.id, items, target, copy)} />
      )}
      {dialog?.t === 'del3d' && (
        <Delete3DData what={dialog.what} folders={dialog.folders} ids={dialog.ids} movingIds={dialog.movingIds} onClose={() => setDialog(null)} onDone={(text) => setNote({ text, at: 0 })} />
      )}
      {dialog?.t === 'prep3d' && (
        <Prepare3DDialog what={dialog.what} items={dialog.items} onClose={() => setDialog(null)} onStarted={(text) => setNote({ text, at: 0 })} />
      )}
      {dialog?.t === 'prepAll' && (
        <PrepareAllDialog request={dialog.request} onClose={() => setDialog(null)} onStarted={(r, inUse) => prepNote(r, dialog.request.what, !!dialog.request.onlyFaces, inUse)} />
      )}
      {dialog?.t === 'emptyTrash' && (
        <ConfirmDialog title="Empty the trash?" confirm="Empty trash" danger onClose={() => setDialog(null)}
          onConfirm={async () => { await api.emptyTrash(); clearUndo(); await reload({ quiet: true }); }}>
          Everything in the trash ({plural(trash?.totalItems ?? 0, 'item')}, {formatBytes(trash?.totalBytes ?? 0)}) is removed for good.
        </ConfirmDialog>
      )}
      {dialog?.t === 'banner' && (
        <BannerPicker folder={dialog.folder} current={bannerOf(dialog.folder.id)?.media ?? null} onClose={() => setDialog(null)} onPicked={async (id) => {
          const f = dialog.folder;
          const was = bannerOf(f.id);
          bannerKnown.current.delete(f.id);
          await api.setBanner(f.id, id, was?.media === id ? was.y : 0.5);
          did(was ? 'Banner changed' : 'Banner set', () => api.setBanner(f.id, was?.media ?? null, was?.y).then(reloadBanner), () => api.setBanner(f.id, id, was?.media === id ? was.y : 0.5).then(reloadBanner));
          if (view.kind === 'folder' && view.id === f.id) setBannerEditOf(id); // then drag it to choose what shows
          reloadBanner();
        }} />
      )}
      {dialog?.t === 'cover' && (
        <CoverPicker folder={dialog.folder} onClose={() => setDialog((d) => (d?.t === 'cover' ? null : d))} onPicked={async (id) => {
          await api.setCover(dialog.folder.id, id);
          await reload({ quiet: true });
          // A new picture: choose what part of it shows (the picker then closes, the editor stays).
          if (id != null && id !== dialog.folder.cover) setDialog({ t: 'coverFrame', folder: dialog.folder.id });
        }} />
      )}
      {dialog?.t === 'coverFrame' && (() => {
        const f = folders.find((x) => x.id === dialog.folder);
        if (!f || f.cover == null) return null;
        return (
          // (starts afresh when the cover itself changes underneath, e.g. right after choosing it)
          <CoverFrameEditor key={`${f.id}:${f.cover}`} folder={f} onClose={() => setDialog(null)} onSave={async (pos) => {
            const was = f.coverPos ?? null;
            await api.setCoverFrame(f.id, f.cover, pos);
            did(pos ? `Adjusted the cover of “${f.name}”` : `“${f.name}” cover framed automatically again`, () => api.setCoverFrame(f.id, f.cover, was), () => api.setCoverFrame(f.id, f.cover, pos));
            await reload({ quiet: true });
          }} />
        );
      })()}
      {dialog?.t === 'shortcuts' && <ShortcutsDialog onClose={() => setDialog(null)} />}
      {dialog?.t === 'deleteMany' && (() => {
        const nItems = dialog.folders.reduce((a, f) => a + f.items, 0);
        const parts = [
          dialog.folders.length ? `${plural(dialog.folders.length, 'folder')} (with ${plural(nItems, 'item')} inside)` : '',
          dialog.items.length ? plural(dialog.items.length, 'selected item') : '',
        ].filter(Boolean);
        if (dialog.keep) {
          return (
            <FolderKeepDialog title={`Move ${parts.join(' and ')} to the trash?`} folders={dialog.folders.length} keep={dialog.keep} note={<NamedElsewhere folders={dialog.folders.map((f) => f.id)} />}
              onClose={() => setDialog((d) => (d?.t === 'deleteMany' ? null : d))}
              lead={`${dialog.folders.slice(0, 6).map((f) => `“${f.name}”`).join(', ')}${dialog.folders.length > 6 ? ' …' : ''}.`}
              onKeep={() => trashFoldersKeeping(dialog.folders, dialog.items)} onDeleteAll={() => askTrash(dialog.folders, dialog.items)} />
          );
        }
        return (
          <ConfirmDialog title={`Move ${parts.join(' and ')} to the trash?`} confirm="Move to trash" danger
            waitFor={dialog.checking ? KEEP_WAIT : undefined} onClose={() => setDialog((d) => (d?.t === 'deleteMany' ? null : d))}
            onConfirm={() => askTrash(dialog.folders, dialog.items)}>
            {dialog.unsure && <div className="notice" style={{ marginBottom: 10 }}>{KEEP_UNSURE}</div>}
            {dialog.folders.length > 0 && <>{dialog.folders.slice(0, 6).map((f) => `“${f.name}”`).join(', ')}{dialog.folders.length > 6 ? ' …' : ''}. </>}
            {looks && (() => {
              const note = markedNote(stillThere(lookGroups.current, new Set(items.map((i) => i.id))), new Set(dialog.items));
              return note && <div className="notice" style={{ marginBottom: 10 }}>Of these, {note}.</div>;
            })()}
            Everything goes to the trash, where you can restore it for 30 days, or press Ctrl+Z right away.
            {dialog.folders.length > 0 && <NamedElsewhere folders={dialog.folders.map((f) => f.id)} />}
          </ConfirmDialog>
        );
      })()}
      {dialog?.t === 'moveFolders' && (
        <FolderPicker title={`Move ${plural(dialog.folders.length, 'folder')} into…`} folders={folders} exclude={dialog.folders.map((f) => f.id)} confirm="Move" {...pickerExtras()}
          onClose={() => setDialog(null)} onPick={(p) => moveFolders(dialog.folders, p)} />
      )}
      {dialog?.t === 'freeCopy' && (
        <FolderPicker title={`Copy ${plural(dialog.ids.length, 'item')} to… (takes no space)`} folders={folders} confirm="Copy" {...pickerExtras()}
          onClose={() => setDialog(null)} onPick={(f) => freeCopyTo(dialog.ids, f)} />
      )}
      {dialog?.t === 'deleteOriginal' && (
        <DeleteOriginalDialog groups={dialog.groups} onCancel={() => { dialog.done?.(false); setDialog(null); }}
          folderName={(id) => (id == null ? NO_FOLDER : folders.find((f) => f.id === id)?.name ?? 'a folder')}
          onChoice={async (c) => {
            const d = dialog;
            setDialog(null);
            try {
              if (c.mode === 'all') await deleteMany(d.folders, [...d.ids, ...d.groups.flatMap(([, cs]) => cs.map((x) => x.id))]);
              else {
                await deleteMany(d.folders, d.ids, d.groups.map(([o]) => [o.id, c.picks.get(o.id)!]));
              }
              d.done?.(true);
            } catch (err) {
              d.done?.(false);
              // (Asked for from the viewer: said over it.)
              if (d.done) say(`Couldn't delete it: ${errText(err)}`, 'problem');
              else setError(errText(err));
            }
          }} />
      )}
      {dialog?.t === 'merge' && <MergeDialog folders={dialog.folders} onClose={() => setDialog(null)} onDone={(m, t, src, trash) => { finishMerge(m, t, src, trash); }} />}
      {dialog?.t === 'note' && (
        <NoteDialog name={dialog.name} note={dialog.note} onClose={() => setDialog(null)} onSave={(n) => saveNote(dialog.folder, dialog.id, dialog.name, n)} />
      )}
      {dialog?.t === 'copies' && (
        <Modal title={dialog.item.copyOf != null ? 'The original and its other copies' : 'Copies that take no space'} onClose={() => setDialog(null)}>
          <p className="muted" style={{ margin: 0, fontSize: 14 }}>These share one stored file with “{dialog.item.name}”, so they take no space.</p>
          <div className="picker">
            {dialog.list.map((x) => (
              <button key={x.id} type="button" className="picker-row" onClick={() => { setDialog(null); showInFolder(x); }}>
                <FolderIcon size={15} /> {x.folderId == null ? NO_FOLDER : folders.find((f) => f.id === x.folderId)?.name ?? 'folder'}
                <span className="faint" style={{ marginLeft: 'auto', fontSize: 12 }}>{x.copyOf == null ? 'original' : 'copy'} · {x.name}</span>
              </button>
            ))}
            {!dialog.list.length && <span className="faint">No other copies.</span>}
          </div>
          <div className="row" style={{ justifyContent: 'flex-end' }}><button type="button" className="btn" onClick={() => setDialog(null)}>Close</button></div>
        </Modal>
      )}
      {dialog?.t === 'tags' && (
        <TagManager onClose={() => setDialog(null)} did={did} onChanged={() => tagsChanged()}
          onSearch={(t) => { setDialog(null); setView({ kind: 'search', tags: [t], names: [], people: [] }); }} />
      )}
      {dialog?.t === 'quickSort' && (
        <QuickSort source={dialog.folder} only={dialog.only} folders={folders} moveStats={moveStats.current} recent={moveRecent.current} onMoved={bumpMoveStat} did={did} undo={undo} redo={redo} steps={sortSteps}
          onClose={(changed) => { setDialog(null); if (changed) { void reload({ quiet: true }); nav.refresh().catch(() => {}); } }} />
      )}
      {dialog?.t === 'duel' && <Duel items={dialog.items} onClose={() => { setDialog(null); void reload({ quiet: true }); }} />}
      {dialog?.t === 'slots' && (
        <SlotMachine folder={dialog.folder} onClose={() => setDialog(null)}
          onPlay={(list, title) => { setDialog(null); playList(list, true, undefined, title); }} />
      )}
      {dialog?.t === 'why' && <WhyHere item={dialog.item} query={dialog.query} kinds={view.filter?.kinds} onClose={() => setDialog(null)} />}
      {!covered && <MuseumHost nav={nav} view={view} onShowFolder={showInFolder} onShowPerson={everythingOf} onOpenPerson={tabs ? openPersonTab : undefined} />}
      {!covered && <FaceToolsHost nav={nav} onChanged={() => { void reload({ quiet: true }); nav.refresh().catch(() => {}); }} />}
      {!covered && <RiverHost nav={nav} onShowFolder={showInFolder} onShowPerson={everythingOf} onOpenPerson={tabs ? openPersonTab : undefined} />}
      {dialog?.t === 'share' && <ShareDialog ids={dialog.ids} folders={dialog.folders} what={dialog.what} onClose={() => setDialog(null)} />}
      {dialog?.t === 'convert' && (
        <ConvertDialog items={dialog.items} target={dialog.target} onClose={() => setDialog(null)} />
      )}
      {dialog?.t === 'animation' && <AnimationDialog items={dialog.items} onClose={() => setDialog(null)} />}
      {dialog?.t === 'dragOut' && (() => {
        const d = dialog;
        let answered = false;
        const answer = (ok: boolean) => { if (!answered) { answered = true; d.resolve(ok); } };
        return (
          <ConfirmDialog title="Copy out of the vault?" confirm="Yes, copy them" onClose={() => { answer(false); setDialog(null); }} onConfirm={() => answer(true)}>
            Dragging items out of the window makes normal, unencrypted copies where you drop them (Explorer, the desktop). Only this time is asked; after that, drag them out again.
          </ConfirmDialog>
        );
      })()}
      {dialog?.t === 'renameMany' && (
        <RenameDialog entries={dialog.entries} onClose={() => setDialog(null)} onRename={doRename} />
      )}
      {dialog?.t === 'moveMixed' && (
        <FolderPicker title={`Move ${[plural(dialog.folders.length, 'folder'), dialog.ids.length ? plural(dialog.ids.length, 'item') : ''].filter(Boolean).join(' and ')} to…`}
          folders={folders} exclude={dialog.folders.map((f) => f.id)} confirm="Move" {...pickerExtras()}
          onClose={() => setDialog(null)} onPick={(p) => moveMixed(dialog.folders, dialog.ids, p)} />
      )}
      {dialog?.t === 'extracted' && (
        <ConfirmDialog title="Remove the remaining empty folder?" confirm="Yes" cancel="No" onClose={() => setDialog(null)}
          onCancel={() => { const d = dialog; setDialog(null); finishExtract(d.folder, d.x, false); }}
          onConfirm={() => finishExtract(dialog.folder, dialog.x, true)}>
          Everything inside “{dialog.folder.name}” moved out of it{dialog.x.parent == null ? '' : ` into “${folders.find((f) => f.id === dialog.x.parent)?.name ?? 'the folder above'}”`}
          {dialog.x.renamed.length > 0 && <> ({dialog.x.renamed.map(([, a, b]) => `“${a}” is now “${b}”`).join(', ')}, because that name was taken)</>}.
          “{dialog.folder.name}” is empty now.
        </ConfirmDialog>
      )}
      {dialog?.t === 'export' && <ExportDialog request={dialog.request} what={dialog.what} onClose={() => setDialog(null)} />}
      {dialog?.t === 'fileInfo' && (
        <FileInfoDialog item={dialog.item} onClose={() => setDialog(null)}
          folder={dialog.item.folderId == null ? NO_FOLDER : (() => {
            const f = folders.find((x) => x.id === dialog.item.folderId);
            return f ? [...f.path.map((c) => c.name), f.name].join(' › ') : 'Its folder';
          })()}
          onExport={() => setDialog({ t: 'export', request: { ids: [dialog.item.id] }, what: `“${dialog.item.name}”` })} />
      )}
      {dialog?.t === 'sheet' && (
        <ContactSheet title={heading} items={shown} onClose={() => setDialog(null)} onOpen={(it) => { setDialog(null); playItems(false, it.id); }} />
      )}
      {ctx && <ContextMenu x={ctx.x} y={ctx.y} title={ctx.title} items={ctx.items} onClose={() => setCtx(null)} />}
      {dialog?.t === 'archivePassword' && (
        <ArchivePasswordDialog key={dialog.rest?.id ?? 0} summary={dialog.summary} onClose={() => setDialog(askPasswords(dialog.next ?? []))}
          onImport={async (pws) => importAsked(await api.startImport(dialog.paths, dialog.target, pws, dialog.rest?.archiveFolder, false, dialog.rest?.id))} />
      )}
    </div>
  );
}

