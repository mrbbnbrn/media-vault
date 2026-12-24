// Typed calls into the Rust backend. When the UI runs in a plain browser
// (design preview, no Tauri), a small in-memory mock answers instead.

import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { noteCall, noteEvent } from './perf';
import { open, save } from '@tauri-apps/plugin-dialog';
export * from './apitypes';
import type { CoverPos } from './coverframe';
import type { Copied, FacesAccepted, FacesBefore, FoldersProtected, KeptTrash, PanicKeyState, Restored, StoredOnce, Suggestion, TagsOn, UnfinishedImport, ViewableAsked, Viewed } from './apitypes';
import type { RiverFace } from './riverplay';
import { itemsOf, type ItemRows } from './itemrows';
import { lockListeners, mockListeners, mockUpscaleListeners } from './mockbus';
// The browser preview's stand-in for the backend: loaded only outside the app.
let mockLoad: Promise<typeof import('./apimock')> | null = null;
const demo = () => (mockLoad ??= import('./apimock'));
import type {
  AppConfig, VaultEntry, SessionInfo, LoginInfo, ExportRequest, ShareRequest, EngineInfo, ScanRequest, ScanStatus, FaceIn, FaceBox, PersonFace, FaceMeasure, FaceEngineStatus, FaceEngineCheck, FaceReview, FaceWas, PeopleMerge, ReviewRequest, OwnerProposal, SortOffers, AnalyseStatus, AnalyseReport, AppState, Kind, Item, FolderCard, FolderBanner, FolderView, ItemFilter, Extracted, TrashView, Stats, Bookmark, TagCount, Named, DropSummary, LocalSet, StorageInfo, CacheInfo, DataInfo, LibraryBackup, StorageTask, LockReason, TransferStatus, TransferQueued, Strays, CheckLeft, LastCheck, UpdateInfo, UpdateStatus, SecondMissing, SecondOffer, SecondStatus, SecondWhen,
} from './apitypes';

let serial = 0;
/**
 * The opening of the vault this window has now. Work that saves something later (a model is at it for seconds)
 * reads this when it begins and gives it along: when that vault was closed meanwhile, and maybe another one
 * opened, the backend refuses it. Item numbers start at 1 in every vault.
 */
export const vaultSession = (): number => serial;
/** Every answer that names the open vault. */
function keepSerial<T extends SessionInfo | null | undefined>(s: T): T {
  if (s?.serial) serial = s.serial;
  return s;
}

let lastLogin: LoginInfo | null = null;
function keepLogin(s: SessionInfo): SessionInfo {
  lastLogin = s.login ?? null;
  return keepSerial(s);
}
/** The login history from the last unlock, once. */
export function takeLogin(): LoginInfo | null {
  const l = lastLogin;
  lastLogin = null;
  return l;
}

/** Kinds of named settings: player presets, saved multi-screen layouts, free-form layouts from the layout editor. */
export type NamedKind = 'preset' | 'layout' | 'freeLayout';

/** One 3D model's room on the graphics card (MB) and its usual time per picture here (ms; null = not measured yet). */
export interface ModelFit {
  model: string;
  /** The most it takes while it runs (0 = not measured yet), and what it keeps between runs. */
  needMb: number;
  heldMb?: number;
  cardMb: number;
  fits: boolean;
  ms?: number | null;
  cpuMs?: number | null;
}

export const inTauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

export const api = {
  /** The 3D models' last runs: device, waiting, loading and running times (gpuroom.rs; the timing panel's report). */
  modelsLog: () => call<import('./perf').ModelRun[]>('models_log'),
  /** A step into diagnostics.log on this PC (steps and sizes only, never names; diaglog.rs). */
  /** Secrets (the recovery words) show: the window is left out of screenshots whatever the setting says. */
  captureHold: (on: boolean): Promise<void> => (inTauri ? call<void>('capture_hold', { on }).catch(() => {}) : Promise.resolve()),
  diagNote: (text: string): Promise<void> => (inTauri ? call<void>('diag_note', { text }).catch(() => {}) : Promise.resolve()),
  /** How much of the graphics card each 3D model took when it ran on this PC (gpuroom.rs). Preview: Best outlines too big. */
  modelsFit: (): Promise<ModelFit[]> =>
    inTauri ? call<ModelFit[]>('models_fit') : Promise.resolve([
      { model: 'birefnet', needMb: 10650, heldMb: 900, cardMb: 6860, fits: false, ms: null, cpuMs: 8200 },
      { model: 'birefnet-fp16', needMb: 5300, heldMb: 480, cardMb: 6860, fits: true, ms: 410, cpuMs: null },
      { model: 'da3-mono-large', needMb: 2460, heldMb: 1400, cardMb: 6860, fits: true, ms: 190, cpuMs: 5200 },
    ]),
  /** The viewer closed (`rest`) or opened: models that keep much of the card are freed a few seconds after it closed (gpuroom.rs). */
  modelsRest: (rest: boolean): Promise<void> => call<void>('models_rest', { rest }),
  /** 3D preparing nobody asked for may use the graphics card now: nobody uses this computer, or our window is in front, and no other program needs the card (userbusy.rs). */
  mayPrepareQuietly: (): Promise<boolean> => call<boolean>('may_prepare_quietly'),
  /** A long job you started runs: the computer doesn't go to sleep by itself meanwhile (userbusy.rs). */
  keepAwake: (on: boolean): Promise<void> => call<void>('keep_awake', { on }),
  /** How the window is used now: the backend's background loops wait or go slower (bgpace.ts, userbusy.rs). */
  setUserBusy: (u: { busy: boolean; video: boolean; paused: boolean; showing: boolean; previews: boolean }) => call<void>('set_user_busy', u),
  /** The vault list comes without sizes the first time (adding them up takes a while): they come here. */
  getState: () => call<AppState>('get_state').then((s) => {
    keepSerial(s?.session);
    return s;
  }),
  vaultSizes: () => call<{ path: string; sizeBytes: number | null }[]>('vault_sizes'),
  saveConfig: (config: AppConfig) => call<AppConfig>('save_config', { config }),
  addVault: (path: string) => call<VaultEntry>('add_vault', { path }),
  forgetVault: (path: string) => call<void>('forget_vault', { path }),
  /** `password` null = a vault without a password. */
  /** `encrypt` false: a vault without encryption (no password, no recovery key; `words` is empty). */
  createVault: (parent: string, name: string, password: string | null, encrypt = true) =>
    call<{ session: SessionInfo; words: string[] }>('create_vault', { parent, name, password, encrypt }).then((r) => {
      keepSerial(r?.session);
      return r;
    }),
  /** Remove the encryption (the current password is checked first, when there is one). Runs in the background. */
  encryptionOff: (current: string | null) => call<SessionInfo>('encryption_off', { current }),
  /** Encrypt a vault without encryption, with this password or none. Returns the new recovery key. */
  encryptionOn: (password: string | null) => call<{ session: SessionInfo; words: string[] }>('encryption_on', { password }),
  /** Carry on with a paused or interrupted change (false: nothing to carry on with). */
  /** `without`: originals that can't be read (EncryptionLeft.objects), deleted for good so it can be finished. */
  encryptionContinue: (without: string[] = []) => call<boolean>('encryption_continue', { without }),
  /** Give up removing the encryption: everything is encrypted again, the password stays. */
  encryptionBack: () => call<SessionInfo>('encryption_back'),
  encryptionStop: () => call<void>('encryption_stop'),
  encryptionRunning: () => call<boolean>('encryption_running'),
  /** Open a vault-without-encryption's Files folder in Explorer. */
  openFilesFolder: () => call<void>('open_files_folder'),
  /** Open a vault that has no password. */
  /** `takeOver` (all three ways to open): a second copy is to be a vault of its own from now on. */
  openVault: (path: string, takeOver = false) => call<SessionInfo>('open_vault', { path, takeOver }).then(keepLogin),
  /** Remove the password (the current one is checked first). */
  turnPasswordOff: (current: string) => call<SessionInfo>('turn_password_off', { current }),
  /** Give a vault without a password one. */
  setPassword: (password: string) => call<SessionInfo>('set_password', { password }),
  unlock: (path: string, password: string, takeOver = false) => call<SessionInfo>('unlock', { path, password, takeOver }).then(keepLogin),
  unlockWithRecovery: (path: string, words: string, takeOver = false) => call<SessionInfo>('unlock_with_recovery', { path, words, takeOver }).then(keepLogin),
  setNewPassword: (password: string) => call<SessionInfo>('set_new_password', { password }),
  changePassword: (current: string, password: string) => call<void>('change_password', { current, password }),
  /** Are these this vault's recovery words? Nothing changes. */
  checkRecovery: (words: string) => call<boolean>('check_recovery', { words }),
  /** `sure` false: the drive stopped answering while they were being saved (the old ones may still count). */
  resetRecovery: (current: string) => call<{ words: string[]; sure: boolean }>('reset_recovery', { current }),
  /** Locks. A reason comes back (and nothing is locked) when the last changes can't be saved, unless `force`. Use lockVault (locking.ts). */
  lock: (force = false) => call<string | null | undefined>('lock_vault', { force }),
  panicKey: () => call<PanicKeyState | null>('panic_key'),
  panicKeyPressed: () => call<void>('panic_key_pressed'),
  unsavedSeen: () => call<void>('unsaved_seen'),
  closeQuestionShown: () => call<void>('close_question_shown'),
  closeAnswer: (anyway: boolean) => call<void>('close_answer', { anyway }),
  /** Whether something you started is running: closing the window then asks first (keepopen.ts). */
  closeWork: (running: boolean) => call<void>('close_work', { running }),
  closeWorkAnswer: (answer: 'shown' | 'stop' | 'stay') => call<void>('close_work_answer', { answer }),
  reportActivity: (kind: 'input' | 'playing') => call<void>('report_activity', { kind }),

  // library
  folders: () => call<FolderCard[]>('library_folders'),
  /** Folders, tags and (with a filter) items in one call; `focusHere` also
   *  points background work at these items first. */
  libraryPage: async (filter: ItemFilter | null, focusHere = false) => {
    const p = await call<{ folders: FolderCard[]; tags: TagCount[]; items: ItemRows | Item[] | null }>('library_page', { filter, focusHere });
    return { ...p, items: p.items && itemsOf(p.items) };
  },
  folderView: (folder: number | null) => call<FolderView>('folder_view', { folder }),
  queryItems: async (filter: ItemFilter) => itemsOf(await call<ItemRows | Item[]>('query_items', { filter })),
  countItems: (filter: ItemFilter) => call<number>('count_items', { filter }),
  getItem: (id: number) => call<Item>('get_item', { id }),
  /** Several items by number, in that order (gone ones and those in the trash are left out). */
  itemsByIds: (ids: number[]) => (ids.length ? call<Item[]>('items_by_ids', { ids }) : Promise.resolve([])),
  createFolder: (parent: number | null, name: string) => call<number>('create_folder', { parent, name }),
  renameFolder: (id: number, name: string) => call<void>('rename_folder', { id, name }),
  /** All or nothing; folders can swap names. */
  renameMany: (folders: [number, string][], items: [number, string][]) => call<void>('rename_many', { folders, items }),
  moveFolder: (id: number, parent: number | null) => call<void>('move_folder', { id, parent }),
  /** Several folders at once (each to its own parent), one save. Stops at the
   *  first that can't move: `done` before it moved, `error` says why. */
  moveFolders: async (moves: [number, number | null][]) => {
    if (!moves.length) return { done: 0, error: null as string | null };
    const r = await call<{ done: number; error: string | null }>('move_folders', { moves });
    return { done: Math.min(r.done, moves.length), error: r.error };
  },
  /** Moves to the trash. */
  deleteFolder: (id: number) => call<number>('delete_folder', { id }),
  /** Several folders to the trash in one go. */
  deleteFolders: (ids: number[]) => (ids.length ? call<number>('delete_folders', { ids }) : Promise.resolve(0)),
  /** Moves to the trash. */
  deleteItems: (ids: number[]) => call<number>('delete_items', { ids }),
  restoreItems: (ids: number[]) => call<Restored>('restore_items', { ids }),
  restoreFolder: (id: number) => call<void>('restore_folder', { id }),
  /** How many of them are there now (the others were deleted for good). */
  restoreFolders: (ids: number[]) => (ids.length ? call<number>('restore_folders', { ids }) : Promise.resolve(0)),
  /** How many favourites and free copies these folders hold, subfolders included (asked before deleting them). */
  foldersProtected: (ids: number[]) => call<FoldersProtected>('folders_protected', { ids }),
  /** Delete these folders but keep their favourites and free copies (and the folders holding them), one stamp. */
  deleteFoldersKeeping: (ids: number[]) => call<KeptTrash>('delete_folders_keeping', { ids }),
  /** Undo of deleteFoldersKeeping: what that stamp took under these folders comes back. */
  restoreTrashed: (ids: number[], stamp: number) => call<void>('restore_trashed', { ids, stamp }),
  /** Move everything inside a folder up into its parent (the folder stays, empty). */
  extractFolder: (id: number) => call<Extracted>('extract_folder', { id }),
  unextractFolder: (id: number, extracted: Extracted) => call<void>('unextract_folder', { id, extracted }),
  trashView: () => call<TrashView>('trash_view'),
  /** What is inside a folder in the trash. */
  trashFolderItems: (id: number) => call<Item[]>('trash_folder_items', { id }),
  deleteForever: (ids: number[]) => call<number>('delete_forever', { ids }),
  deleteFolderForever: (id: number) => call<number>('delete_folder_forever', { id }),
  emptyTrash: () => call<number>('empty_trash'),
  setPinned: (id: number, on: boolean) => call<void>('set_pinned', { id, on }),
  setFolderLook: (id: number, color: string | null, emoji: string | null) => call<void>('set_folder_look', { id, color, emoji }),
  stats: () => call<Stats>('library_stats'),
  markViewed: (id: number) => call<void>('mark_viewed', { id }),
  /** Recently viewed forgets these (null: everything); `everything`: also how often, and where videos were left off. Returns what was there. */
  forgetViewed: (ids: number[] | null, everything: boolean) => call<Viewed[]>('viewed_forget', { ids, everything }),
  restoreViewed: (was: Viewed[]) => call<void>('viewed_restore', { was }),
  /** Folders (with their subfolders) stay out of the river, Today's pick, Memories and Random journey, or come back. */
  leaveOutFolders: (folders: number[], out: boolean) => call<void>('leave_out_folders', { folders, out }),
  randomJourney: () => call<{ folder: number | null; item: number } | null>('random_journey'),
  todaysPick: (day: number) => call<Item | null>('todays_pick', { day }),
  folderSamples: (folder: number, n: number) => call<number[]>('folder_samples', { folder, n }),
  /** Per person folder: the ids of the items showing them (one call for all of them). */
  personItemIds: (people: number[]) => call<[number, number[]][]>('person_item_ids', { people }),
  /** What is on screen (the open folder, null = top level; the items shown): background work does these first. */
  setFocus: (focus: { folder: number | null; inFolder: boolean; ids: number[] } | null) => call<void>('set_focus', { focus }),
  bookmarks: (media: number) => call<Bookmark[]>('bookmarks', { media }),
  addBookmark: (media: number, positionMs: number, note: string) => call<number>('add_bookmark', { media, positionMs, note }),
  updateBookmark: (id: number, positionMs: number, note: string) => call<void>('update_bookmark', { id, positionMs, note }),
  deleteBookmark: (id: number) => call<void>('delete_bookmark', { id }),
  /** Save a file made in the app (frame, GIF) into a folder; returns the new item id. */
  addFileBytes: (folder: number | null, name: string, data: Uint8Array) =>
    callRaw<number>('add_file_bytes', { folder, name }, data),
  /** Save something made from item `from` (an edited copy, a frame, a cut-out, a GIF) next to it, with its date and tags. */
  addCopyBytes: (from: number, name: string, data: Uint8Array, width: number | null = null, height: number | null = null) =>
    callRaw<SavedCopy>('add_copy_bytes', { from, name, width, height }, data),
  moveItems: (ids: number[], folder: number | null) => call<number>('move_items', { ids, folder }),
  setFavourite: (ids: number[], on: boolean) => call<void>('set_favourite', { ids, on }),
  setWeight: (ids: number[], weight: number) => call<void>('set_weight', { ids, weight }),
  setCover: (folder: number, media: number | null) => call<void>('set_cover', { folder, media }),
  // cover framing: media = the cover it was made for (becomes the chosen cover); pos null = automatic again
  setCoverFrame: (folder: number, media: number | null, pos: CoverPos | null) => call<void>('set_cover_frame', { folder, media, pos }),
  // folder banners (banner.rs): media null removes it; y = where to look, 0 top … 1 bottom
  folderBanner: (folder: number) => call<FolderBanner | null>('folder_banner', { folder }),
  setBanner: (folder: number, media: number | null, y?: number) => call<void>('set_banner', { folder, media, y: y ?? null }),
  // faces river (riverfaces.rs): known faces of these people (empty = everyone), no hidden ones, no videos
  riverFaces: (people: number[]) => call<RiverFace[]>('river_faces', { people }),
  allTags: () => call<TagCount[]>('all_tags'),
  // ---- organising
  freeCopy: (ids: number[], folder: number | null) => call<number[]>('free_copy', { ids, folder }),
  itemCopies: (id: number) => call<Item[]>('item_copies', { id }),
  freeCopiesOf: (ids: number[]) => call<[number, Item[]][]>('free_copies_of', { ids }),
  promoteCopy: (old: number, next: number) => call<CopyLinks>('promote_copy', { old, new: next }),
  restoreLinks: (links: CopyLinks) => call<void>('restore_links', { links }),
  /** Real copies (one paste after the other); 'copy-progress' while it works, then 'copy-done'. Stop it with task "copy". */
  copyInto: (ids: number[], folders: number[], target: number | null) => call<Copied>('copy_into', { ids, folders, target }),
  mergePlan: (target: number, sources: number[]) => call<Item[][]>('merge_plan', { target, sources }),
  mergeFolders: (target: number, sources: number[], trash: number[]) => call<Merged>('merge_folders', { target, sources, trash }),
  unmergeFolders: (merged: Merged) => call<void>('unmerge_folders', { merged }),
  setFolderOrder: (ids: number[]) => call<[number, number][]>('set_folder_order', { ids }),
  restoreFolderOrder: (before: [number, number][]) => call<void>('restore_folder_order', { before }),
  tagList: () => call<TagInfo[]>('tag_list'),
  renameTag: (old: string, next: string) => call<TagUse>('rename_tag', { old, new: next }),
  deleteTag: (name: string) => call<TagUse>('delete_tag', { name }),
  restoreTag: (before: TagUse, current: string | null) => call<void>('restore_tag', { before, current }),
  setTagColor: (name: string, color: string | null) => call<string | null>('set_tag_color', { name, color }),
  setNote: (folder: boolean, id: number, note: string | null) => call<string | null>('set_note', { folder, id, note }),
  continueWatching: () => call<Item[]>('continue_watching'),
  suggestFolders: (item: number) => call<{ folder: number; reason: 'face'; score: number }[]>('suggest_folders', { item }),
  exactGroups: (folder: number | null) => call<Item[][]>('exact_groups', { folder }),
  /** Exact copies stay in all their folders and share one stored file; 'once-progress' [bytes read, of how many] while it works. */
  storeItemsOnce: (groups: number[][]) => call<StoredOnce>('store_items_once', { groups }),
  /** The tags of several items: which, and on how many of them. */
  tagsOfItems: (ids: number[]) => call<TagsOn>('tags_of_items', { ids }),
  /** Returns, per tag, the items that newly got it. */
  tagItems: (ids: number[], tags: string[]) => call<[string, number[]][]>('tag_items', { ids, tags }),
  /** Returns the items that had the tag. */
  untagItems: (ids: number[], tag: string) => call<number[]>('untag_items', { ids, tag }),
  /** Returns the tags it didn't have before. */
  tagFolder: (folder: number, tags: string[]) => call<string[]>('tag_folder', { folder, tags }),
  untagFolder: (folder: number, tag: string) => call<void>('untag_folder', { folder, tag }),
  listNamed: <S,>(kind: NamedKind) => call<Named<S>[]>('list_named', { kind }),
  saveNamed: <S,>(kind: NamedKind, item: Named<S>) => call<number>('save_named', { kind, item }),
  deleteNamed: (kind: NamedKind, id: number) => call<void>('delete_named', { kind, id }),

  // thumbnails
  thumbsNeeded: (limit: number) => call<{ id: number; kind: Kind }[]>('thumbs_needed', { limit }),
  saveThumb: (id: number, data: Bytes, width: number | null, height: number | null, durationMs: number | null, sharper = false) =>
    callRaw<void>('save_thumb', { id, width, height, durationMs, sharper }, data),
  /** Older, smaller thumbnails still to remake sharper (ids after..upto). */
  thumbsToSharpen: (after: number, upto: number, limit: number) => call<{ id: number; kind: Kind }[]>('thumbs_to_sharpen', { after, upto, limit }),
  newestItemId: () => call<number>('newest_item_id'),
  /** Older JPEG thumbnails to make again as WebP; `next` = looked at everything up to this id. */
  thumbsToWebp: (after: number, upto: number, limit: number) => call<{ tasks: { id: number; kind: Kind }[]; next: number }>('thumbs_to_webp', { after, upto, limit }),
  countToSharpen: (after: number, upto: number) => call<number>('count_to_sharpen', { after, upto }),
  /** No thumbnail (couldn't be made: `reason`, for the log; or music: `durationMs` = its length when found). */
  thumbFailed: (id: number, durationMs: number | null = null, reason: string | null = null) => call<void>('thumb_failed', { id, durationMs, reason }),
  /** Make the thumbnail with the video tool (for files the window can't read); false = no video tool installed. */
  makeThumbWithTool: (id: number) => call<boolean>('make_thumb_with_tool', { id }),
  /** "Make the thumbnail again": these go and the background work makes them new. Returns how many that is. */
  thumbsAgain: (ids: number[]) => call<number>('thumbs_again', { ids }),
  /** The playable copy (JPEG / MP4) of an original received from the phone; null: none (any more). */
  playableCopy: (id: number) => call<number | null>('playable_copy', { id }),
  /** "Make a viewable copy": of MOV, HEIC… items (a job: "viewable-progress", "viewable-done"; stop it with task "viewable"). */
  makeViewable: (ids: number[]) => call<ViewableAsked>('make_viewable', { ids }),

  // import
  inspectDrop: (paths: string[]) => call<DropSummary>('inspect_drop', { paths }),
  checkArchivePassword: (path: string, password: string) => call<void>('check_archive_password', { path, password }),
  /** `keepArchives`: .7z archives are stored as they are (one file each) instead of unpacked. */
  /** `passwords`: of locked archives, by their path (never saved). A .zip without its own is added as it is. */
  startImport: (paths: string[], target: number | null, passwords: Record<string, string> | null, archiveFolder = true, keepArchives = false, rest: number | null = null) =>
    call<number>('start_import', { paths, target, passwords, archiveFolder, keepArchives, rest }),
  cancelImport: (job: number) => call<void>('cancel_import', { job }),
  /** Ctrl+Z after an import: its items to the trash, and the folders it made that hold nothing else. Returns which. */
  importUndo: (ids: number[], folders: number[]) => call<{ items: number[]; folders: number[] }>('import_undo', { ids, folders }),
  /** Imports a lock or a closed app cut short; `startImport` with its number as `rest` goes on with one. */
  importsUnfinished: () => call<UnfinishedImport[]>('imports_unfinished'),
  importsForget: (ids: number[]) => call<void>('imports_forget', { ids }),

  // storage housekeeping
  storageInfo: () => call<StorageInfo>('storage_info'),
  storageTask: (task: StorageTask) => call<void>('storage_task', { task }),
  cacheInfo: () => call<CacheInfo>('cache_info'),
  dataInfo: () => call<DataInfo>('data_info'),
  /** Delete face data or library backups; returns what happened. */
  deleteData: (what: 'faces' | 'backups' | 'backupsAndWayBack') => call<string>('delete_data', { what }),
  /** Delete what smart search (removed from the app) left in the library; returns the bytes freed. */
  smartDataDelete: () => call<number>('smart_data_delete'),
  /** The library backups the vault keeps, newest first. */
  libraryBackups: () => call<LibraryBackup[]>('library_backups'),
  /** Put a library backup back (the library now is kept as a backup first). */
  restoreLibraryBackup: (name: string) => call<void>('restore_library_backup', { name }),
  // the second copy of the vault (events: second-progress, second-done)
  secondStatus: () => call<SecondStatus>('second_status'),
  /** What a second copy in this folder would take (a moment's writing there shows how fast the drive is). */
  secondLook: (folder: string) => call<SecondOffer>('second_look', { folder }),
  /** Make the second copy in this folder (or go on with the one that is there). */
  secondSet: (folder: string) => call<void>('second_set', { folder }),
  /** `answer`: yes to the question with this id. `startOver`: the old copy may be deleted first when there isn't room for both. */
  secondUpdate: (answer: string | null = null, startOver = false) => call<void>('second_update', { answer, startOver }),
  /** "Leave the copy as it is": not updated, and not brought up again. */
  secondLeave: () => call<void>('second_leave'),
  /** What only the copy has comes into the vault, in the folder "Recovered". */
  secondBring: () => call<void>('second_bring'),
  /** Items whose file is missing in the vault: those the copy has. */
  secondMissing: () => call<SecondMissing>('second_missing'),
  /** Read the copy back and check it: from where the last check stopped, or `fromStart`. */
  secondCheck: (fromStart = false) => call<void>('second_check', { fromStart }),
  /** Put damaged originals of the vault right from the copy: these items, or (null) those the updates found. */
  secondRepair: (ids: number[] | null) => call<void>('second_repair', { ids }),
  secondSettings: (when: SecondWhen, remindDays: number) => call<void>('second_settings', { when, remindDays }),
  /** No second copy any more; its folder stays as it is. */
  secondForget: () => call<void>('second_forget'),
  /** Bytes the removed smart search left in the app's folder (0: nothing). */
  oldModels: () => call<number>('old_models'),
  oldModelsDelete: () => call<number>('old_models_delete'),
  /** Files in the vault no item points to, and items whose file is gone. */
  straysInfo: () => call<Strays>('strays_info'),
  straysLeave: () => call<void>('strays_leave'),
  /** Ctrl+S: write everything to disk now. */
  saveNow: () => call<void>('save_now'),
  saveWithoutWayBack: () => call<void>('save_without_way_back'),
  /** Small remembered UI state for this vault (JSON text). */
  uiGet: (key: string) => call<string | null>('ui_get', { key }),
  uiSet: (key: string, value: string) => call<void>('ui_set', { key, value }),

  // preview clips
  previewsNeeded: (limit: number, prefer: number[]) =>
    call<PreviewTask[]>('previews_needed', { limit, prefer }),
  /** `object`: the file it was made from (PreviewTask); refused when the item has another one by now. */
  savePreview: (id: number, data: Bytes, object: string | null = null) => callRaw<void>('save_preview', { id, object }, data),
  previewFailed: (id: number, reason: string | null = null) => call<void>('preview_failed', { id, reason }),
  /** A tiny preview video made by the window (WebM or MP4 bytes). */
  saveTiny: (id: number, data: Bytes, object: string | null = null) => callRaw<void>('save_tiny', { id, object }, data),
  tinyFailed: (id: number) => call<void>('tiny_failed', { id }),
  /**
   * Make the strip and / or the tiny clip with the video tool, in one go (of a GIF: its clip, whatever the
   * plan; `still`: it doesn't move, nothing is needed); null = no video tool installed.
   */
  makePreviewsWithTool: (id: number, plan: PreviewPlan) => call<{ strip: boolean; tiny: boolean; still: boolean } | null>('make_previews_with_tool', { id, plan }),

  // outside-vault player
  scanLocal: (paths: string[]) => call<LocalSet>('scan_local', { paths }),

  // safety
  /** `goOn`: from where the last check stopped. */
  checkDamage: (goOn = false) => call<void>('check_damage', { goOn }),
  /** A check that didn't get to the end (null: there is none). */
  checkLeft: () => call<CheckLeft | null>('check_left'),
  lastCheck: () => call<LastCheck | null>('last_check'),
  cancelTask: (task: 'storage' | 'check' | 'second' | 'export' | 'share' | 'convert' | 'animation' | 'viewable' | 'update' | 'copy' | 'once') => call<void>('cancel_task', { task }),
  /** Wi-Fi transfer with the phone (transfer.ts keeps the shared state; events: transfer-status / -progress / -done). */
  transferStatus: () => call<TransferStatus>('transfer_status'),
  /** Pairing mode on for 2 minutes (starts listening if needed). */
  transferPairStart: () => call<void>('transfer_pair_start'),
  /** Confirm (or not) that the phone shows the same code. */
  transferPairConfirm: (yes: boolean) => call<void>('transfer_pair_confirm', { yes }),
  transferPairCancel: () => call<void>('transfer_pair_cancel'),
  /** Forget a paired phone. */
  transferForget: (id: string) => call<void>('transfer_forget', { id }),
  /** Send items and folders (everything inside) to the phone: now, or when it connects (`waiting`). transfer.ts `sendToPhone` says what happens. */
  transferSend: (media: number[], folders: number[]) => call<TransferQueued>('transfer_send', { media, folders }),
  /** Stop what is being sent or received, and what waits for the phone (the connection stays). */
  transferCancel: () => call<void>('transfer_cancel'),
  /** Stop making viewable copies of received files. */
  transferCopiesStop: () => call<void>('transfer_copies_stop'),
  exportStart: (request: ExportRequest) => call<void>('export_start', { request }),
  // share as encrypted .7z: "share-progress" (ShareProgress), then "share-done" (ShareDone)
  share7zStart: (request: ShareRequest) => call<void>('share_7z_start', { request }),
  /** Show what the last export or shared archive wrote, in Explorer. */
  showMade: (what: 'export' | 'share') => call<void>('show_made', { what }),
  engineInfo: () => call<EngineInfo>('engine_info'),
  /** "Keep nothing of the web engine on the disk" since this start: null = not asked for, false = the engine wouldn't. */
  enginePrivate: () => call<boolean | null>('engine_private'),
  switchesSet: (values: Record<string, string>) => call<void>('switches_set', { values }),
  /** The page is up; returns a message to show first, if there is one (the window had failed). */
  engineStarted: () => call<string | null>('engine_started'),
  engineRetry: () => call<void>('engine_retry'),
  // updates from a downloaded zip (update.ts)
  updateStatus: () => call<UpdateStatus>('update_status'),
  /** What became of an update, once after the start. */
  updateNews: () => call<{ ok: boolean; text: string } | null>('update_news'),
  /** What a zip holds; throws with the reason when it can't be used. Writes nothing. */
  updateLook: (path: string) => call<UpdateInfo>('update_look', { path }),
  /** Unpack ("update-progress"), save, lock, close and start again. `path` null: the version before. */
  updateInstall: (path: string | null) => call<void>('update_install', { path }),

  // faces
  setPersonFolder: (folder: number, on: boolean) => call<void>('set_person_folder', { folder, on }),
  facesQueue: (request: ScanRequest) => call<number>('faces_queue', { request }),
  facesNeeded: (limit: number) => call<{ id: number; kind: Kind; durationMs: number | null }[]>('faces_needed', { limit }),
  /** model 1 = InsightFace (512 numbers; the faces pack). */
  facesSave: (media: number, faces: FaceIn[], model = 1) => call<number>('faces_save', { media, faces, model }),
  /** Which of these still wait to be scanned. */
  facesWaiting: (ids: number[]) => call<number[]>('faces_waiting', { ids }),
  /** Items the scan couldn't read (one folder with its subfolders, or everywhere). */
  facesUnreadable: (folder: number | null = null) => call<number[]>('faces_unreadable', { folder }),
  facesFailed: (media: number, model = 1) => call<void>('faces_failed', { media, model }),
  facesStatus: () => call<ScanStatus>('faces_status'),
  /** How many items the window's face scan still has (what facesNeeded would list, counted). */
  facesLeft: () => call<number>('faces_left'),
  facesReview: (request?: ReviewRequest) => call<FaceReview>('faces_review', { request: request ?? null }),
  /** Names sure faces automatically; returns how many changed. */
  facesAuto: () => call<number>('faces_auto'),
  facesEngine: () => call<FaceEngineStatus>('faces_engine'),
  /** Both face models on the processor and the graphics card, with times (a few seconds). */
  facesEngineCheck: () => call<FaceEngineCheck>('faces_engine_check'),
  /** Scan everything again with the new model (once). */
  facesUpgrade: () => call<number>('faces_upgrade'),
  /** Faces in one picture (RGBA), found natively; throws when the faces pack isn't there. */
  facesDetect: (request: { width: number; height: number; frameMs: number }, rgba: Uint8Array) => facesDetect(request, rgba),
  /** The upscaler: the five face points (eyes, nose tip, mouth corners) of each face, in picture pixels (needs the faces pack). */
  facesPoints: (request: { width: number; height: number }, rgba: Uint8Array) => facesPoints(request, rgba),
  // a person's faces cut out (facecrops.rs)
  faceCropsList: (person: number) => call<PersonFace[]>('face_crops_list', { person }),
  /** Measures faces (remembered for the session); progress comes as "face-measure-progress" { job, done, total, measured }. */
  faceCropsMeasure: (job: string, ids: number[]) => call<FaceMeasure[]>('face_crops_measure', { job, ids }),
  faceCropsStop: (job: string) => call<void>('face_crops_stop', { job }),
  facesFindOwner: (person: number) => call<OwnerProposal | null>('faces_find_owner', { person }),
  facesHide: (faceIds: number[], hidden: boolean) => call<number>('faces_hide', { faceIds, hidden }),
  /** Joins two people; the answer undoes it (`facesPartPeople`). */
  facesMergePeople: (keep: number, other: number) => call<PeopleMerge>('faces_merge_people', { keep, other }),
  facesPartPeople: (merged: PeopleMerge) => call<void>('faces_part_people', { merged }),
  /** What is said about these faces now, and putting it back (undo of naming, rejecting, hiding). */
  facesSaid: (faceIds: number[]) => call<FaceWas[]>('faces_said', { faceIds }),
  facesPutBack: (was: FaceWas[]) => call<number>('faces_put_back', { was }),
  /** How many photos elsewhere are named after these folders (they lose the name when the folders are deleted for good). */
  facesNamedElsewhere: (folders: number[]) => call<number>('faces_named_elsewhere', { folders }),
  facesNotSame: (a: number, b: number) => call<void>('faces_not_same', { a, b }),
  /** After an import (seconds): queues the new pictures for scanning; returns them. */
  facesAfterImport: (since: number) => call<number[]>('faces_after_import', { since }),
  facesSortOffers: (ids: number[]) => call<SortOffers>('faces_sort_offers', { ids }),
  /** Every recognised person with the photos of them that aren't in their folder yet. */
  /** Every person and their photos outside their folder; or only these items / one folder (with subfolders). */
  facesSortAll: (scope?: { ids?: number[]; folder?: number }) => call<SortOffers>('faces_sort_all', { ids: scope?.ids ?? null, folder: scope?.folder ?? null }),
  /** `seen` given: a whole group named in one go; the app learns from its typical faces and from those you looked at one by one (`seen`). */
  facesAccept: (faceIds: number[], person: number, seen?: number[]) => call<FacesAccepted>('faces_accept', { faceIds, person, seen: seen ?? null }),
  /** Several people's faces confirmed in one go (all or none): [person, their faces]. Returns how many. */
  facesAcceptAll: (answers: [number, number[]][]) => call<number>('faces_accept_all', { answers }),
  /** "See all" of a found group, the least typical faces first (`sure`: clearly typical). */
  facesGroup: (faceIds: number[], skip: number, take: number) => call<Suggestion[]>('faces_group', { faceIds, skip, take }),
  facesReject: (faceIds: number[], person: number) => call<void>('faces_reject', { faceIds, person }),
  /** `group`: a found group named in one go, as in `facesAccept` (`seen` too). */
  facesNewPerson: (name: string, parent: number | null, faceIds: number[], group = false, seen?: number[]) =>
    call<{ folder: number; accepted: FacesAccepted }>('faces_new_person', { name, parent, faceIds, group, seen }),
  /** `hidden`: the "not important" faces too (marked with `hidden`). */
  facesOf: (media: number, hidden = false) => call<FaceBox[]>('faces_of', { media, hidden }),
  /** "Reset and re-scan": forget every face in these items and look again. The answer undoes it. */
  facesReset: (media: number[]) => call<FacesBefore[]>('faces_reset', { media }),
  facesResetUndo: (before: FacesBefore[]) => call<void>('faces_reset_undo', { before }),
  /** "Disable / Enable face search for this folder" (and its subfolders). Returns how many items left / joined the scan queue. */
  facesFolderOff: (folder: number, off: boolean) => call<number>('faces_folder_off', { folder, off }),
  /** The folders where face search was turned off. */
  facesOffFolders: () => call<number[]>('faces_off_folders'),
  /** "Don't make preview clips here" (subfolders too) / on again. */
  previewsFolderOff: (folders: number[], off: boolean) => call<void>('previews_folder_off', { folders, off }),
  previewsOffFolders: () => call<number[]>('previews_off_folders'),
  /** "Delete preview clips here" (subfolders too): how many videos lost their clips. */
  previewsDeleteFolders: (folders: number[]) => call<number>('previews_delete_folders', { folders }),
  /** "Stop face search": everything waiting to be scanned leaves the queue. Returns how many. */
  facesStop: () => call<number>('faces_stop'),
  /** "Delete face data…" for a folder and its subfolders. Returns how many faces went. */
  facesDeleteFolder: (folder: number) => call<number>('faces_delete_folder', { folder }),
  facesDeleteItems: (ids: number[]) => call<number>('faces_delete_items', { ids }),
  /** "Who is it?": [person folder, how likely 0–99], most likely first. */
  facesMatches: (face: number) => call<[number, number][]>('faces_matches', { face }),
  facesOfMany: (media: number[]) => call<[number, FaceBox[]][]>('faces_of_many', { media }),
  setResume: (id: number, ms: number | null) => call<void>('set_resume', { id, ms }),
  facesUnsure: (person: number) => call<Item[]>('faces_unsure', { person }),

  // the native analysis pass: thumbnails, fingerprints and faces from one decode
  analyseStart: (options: { facesPaused: boolean; facesAway: boolean }) => call<AnalyseStatus>('analyse_start', { options }),
  analyseStatus: () => call<AnalyseStatus>('analyse_status'),
  analyseKick: () => call<void>('analyse_kick'),
  /** Remake one thumbnail natively; false when the window has to. */
  analyseThumb: (id: number) => call<boolean>('analyse_thumb', { id }),
  /** The self-test: the whole pass now for these items. */
  analyseNow: (ids: number[]) => call<AnalyseReport[]>('analyse_now', { ids }),
  similarNeeded: (limit: number) => call<{ id: number; kind: Kind }[]>('similar_needed', { limit }),
  similarSave: (id: number, hash: string, sharpness: number) => call<void>('similar_save', { id, hash, sharpness }),
  similarFailed: (id: number) => call<void>('similar_failed', { id }),
  similarStatus: () => call<{ total: number; done: number }>('similar_status'),
  /** Groups of look-alikes, biggest first, each with its best picture first. */
  similarGroups: (level: SimilarLevel, folder: number | null, videos: boolean) =>
    call<Item[][]>('similar_groups', { level, folder, videos }),
  similarTo: (id: number) => call<{ item: Item; score: number }[]>('similar_to', { id }),

  // video tool (ffmpeg): convert, animation from pictures
  videoToolInfo: () => call<VideoToolInfo | undefined>('video_tool_info'),
  /** Runs in the background: 'convert-progress' events, then 'convert-done'. */
  convertStart: (request: ConvertRequest) => call<void>('convert_start', { request }),
  /** Ctrl+Z and Ctrl+Y after converting: `swaps` and `made` as 'convert-done' gave them (doing it again gives new swaps). */
  convertUndo: (swaps: ConvertSwap[], made: number[]) => call<void>('convert_undo', { swaps, made }),
  convertRedo: (swaps: ConvertSwap[], made: number[]) => call<ConvertSwap[]>('convert_redo', { swaps, made }),
  /** Runs in the background: 'animation-progress' events, then 'animation-done'. */
  animationStart: (request: AnimationRequest) => call<void>('animation_start', { request }),
  cancelVideoTask: (task: VideoTask) => call<void>('cancel_task', { task }),
  /** Part of a video saved as a new MP4 next to it (with its sound). Runs in the background: 'cut-progress' events, then 'cut-done'. */
  cutStart: (request: CutRequest) => call<void>('cut_start', { request }),
  // beat detection from the computer's own sound (Windows; nothing is recorded)
  /** True where listening to the computer's sound can work (Windows). */
  beatsSupported: () => call<boolean>('beats_supported'),
  /** Start listening; "beat" and "beat-level" events follow. Safe to call twice. */
  beatsStart: () => call<void>('beats_start'),
  beatsStop: () => call<void>('beats_stop'),
  /** What the listener is doing (device, errors, recent log); "beat-status" events follow changes. */
  beatsStatus: () => call<BeatStatus>('beats_status'),

  // duel mode: pick the better of two; Elo ratings set the slideshow weights
  duelRatings: (ids: number[]) => call<DuelState[]>('duel_ratings', { ids }),
  duelResult: (winner: number, loser: number) => call<DuelOutcome>('duel_result', { winner, loser }),
  /** Undo: put items back as they were (`before` of a DuelOutcome). */
  duelRestore: (states: DuelState[]) => call<void>('duel_restore', { states }),

  // "Why is this here?" (explain.rs): the search's own rules, item by item.
  explainMatch: (id: number, filter: ItemFilter) => call<Explanation>('explain_match', { id, filter }),
  // the slot machine (slots.rs): pictures of a folder and its subfolders, with people and tag groups
  slotData: (folder: number | null) => call<SlotData>('slot_machine_data', { folder }),
  // offline AI upscaler (Rust: upscale.rs; window side: components/Upscale.tsx)
  upscaleInfo: () => call<UpscalerInfo>('upscale_info'),
  /** Sends the picture's pixels; 'upscale-progress' events follow, then 'upscale-done'. Returns the job number. */
  upscaleStart: (request: UpscaleRequest, rgba: Uint8Array) => upscaleStart(request, rgba),
  /** Stops the running upscale (its 'upscale-done' says cancelled). */
  upscaleCancel: () => call<void>('upscale_cancel'),
  /** Saves a result as a new item next to the original. */
  upscaleSave: (token: number) => call<UpscaleSaved>('upscale_save', { token }),
  /** The viewer closed: forget results, free the models' memory. */
  upscaleForget: () => call<void>('upscale_forget'),
  // 3D photos: depth maps for gentle parallax in slideshows (Rust: depth.rs; window side: depth.ts, components/Depth3D.tsx)
  /** What 3D photos will use for this choice (model '' = the best installed). */
  depthInfo: (model = '', detail: DepthDetail = 'standard') => call<DepthInfo>('depth_info', { model, detail }),
  /** Every depth model, installed or not (Settings → 3D photos). */
  depthModels: () => call<DepthModel[]>('depth_models'),
  /** Settings → 3D photos → Test speed. */
  depthBenchmark: (id: string, detail: DepthDetail) => call<DepthBenchmark>('depth_benchmark', { id, detail }),
  /** Sends the picture's pixels (DepthInfo.inputSide square); the depth map comes back. */
  depthEstimate: (request: DepthRequest, rgba: Uint8Array) => depthEstimate(request, rgba),
  /** Several frames of one size (prepared 3D for videos): one turn on the graphics card; a video model takes them together. */
  depthEstimateMany: (request: DepthRequest, frames: Uint8Array[]) => estimateMany('depth_estimate_many', request, frames),
  /** The viewer closed: free the model's memory. */
  depthForget: () => call<void>('depth_forget'),
  /** Real 3D (SHARP), an experiment: whether it is there, and a picture's scene (sharp.rs). */
  sharpInfo: () => call<SharpInfo>('sharp_info'),
  sharpEstimate: (job: number, rgba: Uint8Array) => sharpEstimate(job, rgba),
  /** The picture of this job was left: not started any more, or asked to end. */
  sharpCancel: (job: number) => call<void>('sharp_cancel', { job }),
  // Subject effects (Lift-off and friends): a subject outline per picture (Rust: subject.rs; window side: subject.ts, components/Depth3D.tsx)
  /** What the subject effects will use for this choice (model '' = the best installed). */
  subjectInfo: (model = '') => call<SubjectInfo>('subject_info', { model }),
  /** Every subject outline model, installed or not. */
  subjectModels: () => call<SubjectModel[]>('subject_models'),
  /** Test speed for one subject outline model. */
  subjectBenchmark: (id: string) => call<SubjectBenchmark>('subject_benchmark', { id }),
  /** Sends the picture's pixels (SubjectInfo.inputSide square); the subject outline comes back (255 = subject). */
  subjectEstimate: (request: SubjectRequest, rgba: Uint8Array) => subjectEstimate(request, rgba),
  /** Several frames of one size: one turn on the graphics card, the model loaded once. */
  subjectEstimateMany: (request: SubjectRequest, frames: Uint8Array[]) => estimateMany('subject_estimate_many', request, frames),
  /** Free the subject model's memory. */
  subjectForget: () => call<void>('subject_forget'),
  // Layered 3D: filling in the background behind the subject (Rust: inpaint.rs; window side: inpaint.ts, plate.ts)
  /** Every background fill model (MI-GAN, LaMa), installed or not. */
  inpaintModels: () => call<InpaintModel[]>('inpaint_models'),
  /** What the background fill will use for this choice. */
  inpaintInfo: (model = '') => call<InpaintInfo>('inpaint_info', { model }),
  /** Sends a square picture (InpaintInfo.inputSide) and its mask (255 = fill this in); the filled picture comes back. */
  inpaintEstimate: (request: InpaintRequest, rgba: Uint8Array, mask: Uint8Array) => inpaintEstimate(request, rgba, mask),
  inpaintBenchmark: (id: string) => call<InpaintBenchmark>('inpaint_benchmark', { id }),
  inpaintForget: () => call<void>('inpaint_forget'),
  // Saved depth maps and outlines (pictures only; kept in the vault, encrypted)
  /** A saved depth map or outline of an item (exactly what depth_estimate / subject_estimate sent back), or null when none is saved. */
  derivedGet: (item: number, kind: DerivedKind, model: string) => derivedGet(item, kind, model),
  /** Saves a depth map or outline (the bytes as depth_estimate / subject_estimate sent them back). `session`: vaultSession() when working it out began. */
  derivedPut: (item: number, kind: DerivedKind, model: string, bytes: Uint8Array, session: number) => callRaw<void>('derived_put', { session, item, kind, model }, bytes),
  /** Forgets the saved ones (of one kind, all the pictures' kinds with 'pictures', or all); how many were removed. */
  derivedClear: (kind?: DerivedKind | 'pictures', session = serial) => call<number>('derived_clear', kind ? { session, kind } : { session }),
  derivedStats: () => call<DerivedStats>('derived_stats'),
  /** Items that already have a saved map of this kind for this model. */
  derivedHave: (kind: DerivedKind, model: string) => call<number[]>('derived_have', { kind, model }),
  /** These pictures sorted by what the face scan found. */
  facesSplit: (items: number[]) => call<FaceSplit>('faces_split', { items }),
  /** What is saved for these items, per kind and model. */
  derivedSummary: (items: number[]) => call<DerivedGroup[]>('derived_summary', { items }),
  /** Remove these items' maps of these kinds and models; how many went. */
  derivedRemove: (items: number[], which: [DerivedKind, string][], session = serial) => call<number>('derived_remove', { session, items, which }),
  /** Which pieces of an item's prepared 3D are really there under this tag (their numbers). */
  derivedPieces: (item: number, tag: string) => call<number[]>('derived_pieces', { item, tag }),
  /** Remove pieces of an item's prepared 3D that its index doesn't name (their numbers). */
  derivedDropPieces: (item: number, tag: string, pieces: number[], session: number) => call<number>('derived_drop_pieces', { session, item, tag, pieces }),
  // Prepared 3D for videos (video3d.rs): the frames decoded by ffmpeg, a few at a time
  /** Start decoding a video's frames at this size from `start` seconds on. */
  video3dOpen: (item: number, width: number, height: number, start: number) => call<{ id: number; width: number; height: number }>('video3d_open', { item, width, height, start }),
  /** The next frames: u32 count, u8 1 = no more, 3 bytes, f64 times, then the RGBA frames. */
  video3dRead: (id: number, max: number) => video3dRead(id, max),
  video3dClose: (id: number) => call<void>('video3d_close', { id }),

  // saving a rotation from the viewer (rotate.rs); `quarter` = clockwise quarter turns
  /** A JPEG, losslessly (its EXIF orientation). */
  rotatePicture: (item: number, quarter: number) => call<Turned>('rotate_picture', { item, quarter }),
  /** PNG, WebP or GIF turned by the window: replaces the stored file. */
  rotateReplace: (request: { itemId: number; quarter: number; lossless: boolean }, file: Uint8Array) => rotateReplace(request, file),
  /** A video: only its rotation changes (an unusual file needs the video tool). */
  rotateVideo: (item: number, quarter: number) => call<Turned>('rotate_video', { item, quarter }),
  /** Ctrl+Z: the file from before comes back. */
  rotateUndo: (turned: Turned) => call<void>('rotate_undo', { turned }),
};

/** An item whose preview clips are still to make. */
export interface PreviewTask {
  id: number;
  kind: 'video' | 'gif';
  /** The file they are made from (saveTiny). */
  object: string;
  durationMs: number | null;
  needStrip: boolean;
  /** The clip is missing, or an old small one. */
  needTiny: boolean;
  /** There is no clip at all yet. */
  noClip: boolean;
}

/** What the video tool makes of a video for the grid (previews.ts previewPlan). */
export interface PreviewPlan {
  /** Where each piece starts (seconds). */
  starts: number[];
  /** The tiny clip: this much of each piece (seconds). */
  piece: number;
  /** The frame strip: `per` frames from each piece, one every `step` seconds. */
  step: number;
  per: number;
  strip: boolean;
  tiny: boolean;
}

/** What "Save rotation" changed (handed back to undo it). */
export interface Turned {
  item: number;
  quarter: number;
  /** Free copies that share the file and turned too. */
  copies: number;
  /** Nothing was re-encoded. */
  lossless: boolean;
  /** The old file, as an item in the trash (when encoding it again lost something). */
  kept?: number | null;
  oldObject: string;
  newObject: string;
  oldThumb: string | null;
  oldPreview: string | null;
  oldSize: number;
  oldSha: string;
  oldWidth: number | null;
  oldHeight: number | null;
  width: number | null;
  height: number | null;
}

async function rotateReplace(request: { itemId: number; quarter: number; lossless: boolean }, file: Uint8Array): Promise<Turned> {
  if (!inTauri) return (await demo()).mock.call('rotate_replace', { request }) as Promise<Turned>;
  try {
    return await invoke<Turned>('rotate_replace', upscaleBody(request as unknown as UpscaleRequest, file));
  } catch (e) {
    throw new Error(typeof e === 'string' ? e : String(e));
  }
}

// ---- why is this here? / slot machine ----------------------------------------------

/** Character ranges [start, end) in the original text (count with Array.from). */
export type Ranges = [number, number][];

export interface Explanation {
  item: Item;
  /** Passes every rule of the search (the same answer the search gives). */
  matched: boolean;
  folderPath: string[];
  names: { word: string; found: boolean; inName: Ranges; inNote: Ranges; inFolderPath: boolean }[];
  tags: { tag: string; found: boolean; own: boolean; fromFolders: string[] }[];
  people: { id: number; name: string; found: boolean; inFolder: boolean; faces: number }[];
  filters: { filter: 'kind' | 'favourites' | 'recent' | 'folder' | 'trash'; passed: boolean; wants: string; has: string }[];
}

export interface SlotData {
  items: Item[];
  groups: { kind: 'person' | 'tag'; key: string; label: string; items: number[] }[];
}

// ---- duel mode -----------------------------------------------------------------

export interface DuelState {
  id: number;
  /** 1000 for items that never duelled. */
  elo: number;
  duels: number;
  weight: number;
}

export interface DuelOutcome {
  winnerElo: number;
  loserElo: number;
  winnerWeight: number;
  loserWeight: number;
  /** Both items before this duel (winner first), for undo. */
  before: DuelState[];
}

// ---- video tool (ffmpeg) -----------------------------------------------------

export interface VideoToolInfo {
  available: boolean;
  version: string | null;
}

export type ConvertTarget = 'mp4' | 'webm' | 'gif' | 'jpg' | 'png' | 'webp';
export type VideoTask = 'convert' | 'animation' | 'cut';

export interface CutRequest {
  item: number;
  /** Seconds into the video. */
  start: number;
  end: number;
  /** Re-encoded, on the exact frames (otherwise copied as it is, from the keyframe before the start). */
  exact: boolean;
  name: string;
}

/** Payload of 'cut-done'. */
export interface CutDone {
  id: number | null;
  name: string;
  /** An identical item was already there and is used (nothing new to undo). */
  reused: boolean;
  cancelled: boolean;
  error: string | null;
}

/** What add_copy_bytes saved. */
export interface SavedCopy {
  id: number;
  /** An identical item was already there and is used (nothing new to undo). */
  reused: boolean;
}

export interface ConvertRequest {
  ids: number[];
  target: ConvertTarget;
  /** Put the originals in the trash once the new items are saved. */
  replace: boolean;
}

/** Payload of 'convert-progress' and 'animation-progress'. */
export interface VideoToolProgress {
  task: VideoTask;
  done: number;
  total: number;
  name: string;
  /** Everything together, 0…1. */
  fraction: number;
}

/** An original and what took its place (takeplace.rs). Only handed back as it is. */
export interface ConvertSwap { old: number; new: number; made: boolean; covers: number[]; banners: number[]; viewableFor: number[]; links: [number, number | null][] }

/** Payload of 'convert-done'. */
export interface ConvertDone {
  converted: number;
  created: number[];
  /** The new ones that replaced nothing, and what took whose place (for Ctrl+Z). */
  made?: number[];
  swaps?: ConvertSwap[];
  replaced: number;
  failed: [string, string][];
  cancelled: boolean;
  error: string | null;
}

export interface AnimationRequest {
  /** In the order they should appear. */
  ids: number[];
  format: 'gif' | 'mp4';
  secondsPerImage: number;
  /** 0 = the first picture's own width. */
  width: number;
  quality: 'low' | 'medium' | 'high';
  loopForever: boolean;
  fit: 'bars' | 'crop';
}

/** Payload of 'animation-done'. */
export interface AnimationDone {
  id: number | null;
  name: string;
  skipped: [string, string][];
  cancelled: boolean;
  error: string | null;
}

/** Payload of the "beat" event. */
export interface BeatEvent {
  /** Milliseconds since listening started. */
  t_ms: number;
  /** 0..1, how clearly the beat stood out. */
  strength: number;
  /** Tempo estimate once there is a steady one. */
  bpm: number | null;
}

/** Payload of the "beat-level" event (about 10 a second). */
export interface BeatLevelEvent {
  level: number;
}

/** What the beat listener is doing (beats_status, and the "beat-status" event). */
export interface BeatStatus {
  state: 'off' | 'starting' | 'listening' | 'error';
  /** The sound output being listened to, e.g. "Speakers (Realtek(R) Audio)". */
  device: string | null;
  /** e.g. "48 kHz · stereo · 32-bit float". */
  format: string | null;
  error: string | null;
  /** Sound arrived in the last second (Windows sends nothing while all is quiet). */
  receiving: boolean;
  /** Windows volume of that output, 0..1. */
  volume: number | null;
  muted: boolean;
  /** The last few things that happened, oldest first. */
  log: string[];
}

export type SimilarLevel = 'strict' | 'normal' | 'loose';

export function onEvent<T>(name: string, cb: (payload: T) => void): Promise<UnlistenFn> {
  if (!inTauri) {
    // Browser preview: events sent by the mock.
    const set = mockListeners.get(name) ?? new Set();
    mockListeners.set(name, set);
    const f = cb as (p: unknown) => void;
    set.add(f);
    return Promise.resolve(() => {
      set.delete(f);
    });
  }
  return listen<T>(name, (e) => {
    noteEvent(name);
    cb(e.payload);
  });
}

const isWindows = typeof navigator !== 'undefined' && /Windows/i.test(navigator.userAgent);

/** URL for a custom protocol path (Windows uses http://<scheme>.localhost). */
function proto(scheme: string, path: string): string {
  return isWindows ? `http://${scheme}.localhost/${path}` : `${scheme}://localhost/${path}`;
}

export const mediaUrl = (id: number) => proto('vault', `media/${id}`);
/**
 * An item's thumbnail. `v` (the item's `thumbV`, or a counter) makes the
 * address change when the thumbnail is remade, so no old copy is shown;
 * `small` asks for the 256 px one (made per folder in the background; the
 * big one comes until it is there).
 */
export const thumbUrl = (id: number, v?: string | number | null, small = false) => {
  const q = [v != null && v !== '' ? `v=${v}` : '', small ? 'small=1' : ''].filter(Boolean).join('&');
  return proto('vault', `thumb/${id}${q ? `?${q}` : ''}`);
};
/** An item's thumbnail address, versioned (see `thumbUrl`). */
export const itemThumbUrl = (it: { id: number; thumbV?: string | null }, small = false) => thumbUrl(it.id, it.thumbV, small);
/** Longest side of small thumbnails (thumbpages.rs). */
export const SMALL_THUMB = 256;
/**
 * Is the small thumbnail sharp enough for a tile `w` × `h` (CSS px) showing
 * a picture of `pw` × `ph` cropped to fill it (`cover`) or whole (`contain`)?
 * Counts the screen's pixel density; a little upscaling (10%) is allowed.
 */
export function smallEnough(w: number, h: number, pw: number | null | undefined, ph: number | null | undefined, fit: 'cover' | 'contain' = 'cover', dpr = typeof devicePixelRatio === 'number' ? devicePixelRatio : 1): boolean {
  if (!pw || !ph || w <= 0 || h <= 0) return false;
  const s = fit === 'cover' ? Math.max(w / pw, h / ph) : Math.min(w / pw, h / ph);
  // The picture's longest side as drawn, in device pixels.
  const need = s * Math.max(pw, ph) * dpr;
  return need <= SMALL_THUMB * 1.1;
}
export const previewUrl = (id: number) => proto('vault', `preview/${id}`);
/** An item's preview clip. `made`: how many times it was made while the window is open (a new clip is a new address). */
export const tinyUrl = (id: number, made = 0) => proto('vault', `tiny/${id}`) + (made ? `?n=${made}` : '');
export const localUrl = (key: string) => proto('local', `f/${key}`);

export async function pickFolder(title: string): Promise<string | null> {
  if (!inTauri) return (await demo()).mock.pickFolder();
  const r = await open({ directory: true, multiple: false, title });
  return typeof r === 'string' ? r : null;
}

/** The zip of an update. */
export async function pickUpdateZip(): Promise<string | null> {
  if (!inTauri) return 'D:\\Downloads\\MediaVault-app-windows.zip';
  const r = await open({ multiple: false, title: 'Choose the zip you downloaded', filters: [{ name: 'Zip file', extensions: ['zip'] }] });
  return typeof r === 'string' ? r : null;
}

/** Save dialog for the shared archive. */
export async function pickSave7z(title: string, defaultPath: string): Promise<string | null> {
  if (!inTauri) return `D:\\Shared\\${defaultPath}`;
  const r = await save({ title, defaultPath, filters: [{ name: '7-Zip archive', extensions: ['7z'] }] });
  return typeof r === 'string' ? r : null;
}

export async function onLocked(cb: (reason: LockReason) => void): Promise<UnlistenFn> {
  if (!inTauri) {
    lockListeners.push(cb);
    return () => {};
  }
  return listen<LockReason>('vault-locked', (e) => cb(e.payload));
}

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  const t0 = performance.now();
  try {
    if (!inTauri) return (await (await demo()).mock.call(cmd, args ?? {})) as T;
    return await invoke<T>(cmd, args);
  } catch (e) {
    throw e instanceof Error ? e : new Error(typeof e === 'string' ? e : String(e));
  } finally {
    noteCall(cmd, performance.now() - t0);
  }
}

/** Bytes for the backend (a plain number array still works, but costs a copy). */
export type Bytes = Uint8Array | ArrayLike<number>;

/**
 * A request carrying bytes, as one raw body instead of JSON (where every
 * byte would become a number in text): 4 bytes JSON length (little-endian),
 * the other arguments as JSON, then the bytes.
 */
export function rawBody(args: Record<string, unknown>, data: Bytes): Uint8Array {
  const bytes = data instanceof Uint8Array ? data : Uint8Array.from(data);
  const json = new TextEncoder().encode(JSON.stringify(args));
  const body = new Uint8Array(4 + json.length + bytes.length);
  new DataView(body.buffer).setUint32(0, json.length, true);
  body.set(json, 4);
  body.set(bytes, 4 + json.length);
  return body;
}

async function callRaw<T>(cmd: string, args: Record<string, unknown>, data: Bytes): Promise<T> {
  const t0 = performance.now();
  try {
    if (!inTauri) return (await (await demo()).mock.call(cmd, { ...args, data })) as T;
    return await invoke<T>(cmd, rawBody(args, data));
  } catch (e) {
    throw e instanceof Error ? e : new Error(typeof e === 'string' ? e : String(e));
  } finally {
    noteCall(cmd, performance.now() - t0);
  }
}

// ---- browser-only mock -------------------------------------------------------

// ---- Windows Explorer: drag out, copy/paste (Rust: winshell) ----------------------
// Kept apart from `api` above. Off Windows every call fails with "This only
// works on Windows.". See dragout.ts and winclip.ts for how to use them.

export interface ClipboardContent {
  /** Files and folders copied in Explorer (full paths): import them like a drop. */
  files: string[];
  /** A copied picture (screenshot, image from a browser…) as PNG bytes. */
  imagePng: number[] | null;
  /** The clipboard holds items Ctrl+C'd in this app. */
  ours: boolean;
}

export const winshell = {
  /** Start a real Windows drag of these items/folders (the mouse button must still be held). */
  dragOut: (ids: number[], folders: number[]) => call<'copied' | 'copying' | 'cancelled'>('drag_out', { ids, folders }),
  /** Ctrl+C: offer these items/folders to Explorer. Explorer asks before copying. Returns the file count. */
  clipboardPutFiles: (ids: number[], folders: number[]) => call<number>('clipboard_put_files', { ids, folders }),
  /** Take our items off the clipboard, if they are still on it. */
  clipboardClearOurs: () => call<void>('clipboard_clear_ours'),
  /** What is on the clipboard (undefined in the browser preview). */
  clipboardRead: () => call<ClipboardContent | undefined>('clipboard_read'),
  /** Changes each time anything is put on the Windows clipboard (0: not known). */
  clipboardNumber: () => call<number | undefined>('clipboard_number'),
  /** Save a pasted picture as a new item (the same path as saving a video frame). */
  importImageBytes: (folder: number | null, name: string, bytes: Uint8Array) => api.addFileBytes(folder, name, bytes),
};

// ---- organising -------------------------------------------------------------------------
export interface CopyLinks { items: [number, number | null][] }
export interface Merged {
  items: [number, number | null][];
  folders: [number, number | null][];
  emptied: number[];
  trashed: number[];
  /** Person folders that were joined, and those left (empty) because the target isn't one person. */
  people?: PeopleMerge[];
  keptPeople?: number[];
  itemTags?: [number, number][];
  folderTags?: [number, number][];
  /** Folders that are left out of the river and picks because one merged into them was. */
  leftOut?: number[];
}
export interface TagInfo { name: string; color: string | null; items: number; folders: number }
/** `both…`: who had the tag it was merged into already. */
export interface TagUse { name: string; color: string | null; items: number[]; folders: number[]; bothItems?: number[]; bothFolders?: number[] }

// ---- background jobs, vault growth (Rust: lib.rs, growth.rs) ---------------------------

/** Thumbnails and preview clips still to make. */
export interface BackgroundLeft {
  thumbs: number;
  previews: number;
}

export interface GrowthMonth {
  /** "2026-10" */
  month: string;
  /** Files added that month and their size. */
  items: number;
  bytes: number;
  /** Everything stored at the end of that month. */
  totalItems: number;
  totalBytes: number;
}

/** Stored size by the month things were added. Free copies count once; the trash counts (it still takes space). */
export interface Growth {
  months: GrowthMonth[];
  totalItems: number;
  totalBytes: number;
  last30Items: number;
  last30Bytes: number;
  trashItems: number;
  trashBytes: number;
}

export const jobsApi = {
  backgroundLeft: () => (inTauri ? call<BackgroundLeft>('background_left') : Promise.resolve<BackgroundLeft>({ thumbs: 0, previews: 0 })),
  vaultGrowth: () => (inTauri ? call<Growth>('vault_growth') : demo().then((m) => new Promise<Growth>((r) => setTimeout(() => r(m.mockGrowth()), 80)))),
};
// ---- offline AI upscaler -------------------------------------------------------------------

export type UpscaleModel = 'realesrgan' | 'gfpgan';

export interface UpscalerInfo {
  available: boolean;
  /** Why not, in one sentence. */
  problem: string | null;
  /** Where the pack is looked for. */
  folder: string | null;
  /** 'gpu' or 'cpu' (a guess until it has run once: see deviceKnown). */
  device: 'gpu' | 'cpu' | null;
  deviceKnown: boolean;
  /** Why the graphics card isn't used (it refused; it is tried again later). */
  cardProblem?: string | null;
}

export interface UpscaleRequest {
  itemId: number;
  /** The pixels sent: width × height × 4 (RGBA). */
  width: number;
  height: number;
  model: UpscaleModel;
  /** Per face: eye on the picture's left, other eye, nose tip, mouth left, mouth right (pixels). */
  faces: [number, number][][];
}

/** Payload of 'upscale-progress'. */
export interface UpscaleProgress {
  job: number;
  fraction: number;
  stage: 'loading' | 'picture' | 'faces' | 'finishing';
}

/** Payload of 'upscale-done'. */
export interface UpscaleDone {
  job: number;
  /** Show it with upscaledUrl(token). */
  token: number | null;
  width: number;
  height: number;
  factor: number;
  faces: number;
  device: 'gpu' | 'cpu' | null;
  /** It ran on the processor because the graphics card refused: why. */
  cardProblem?: string | null;
  cancelled: boolean;
  error: string | null;
}

export interface UpscaleSaved {
  id: number;
  name: string;
}

export const upscaledUrl = (token: number) => proto('vault', `upscaled/${token}`);

/** Body: 4 bytes (little-endian) JSON length, the request as JSON, then RGBA. */
export function upscaleBody(request: UpscaleRequest, rgba: Uint8Array): Uint8Array {
  const json = new TextEncoder().encode(JSON.stringify(request));
  const body = new Uint8Array(4 + json.length + rgba.length);
  new DataView(body.buffer).setUint32(0, json.length, true);
  body.set(json, 4);
  body.set(rgba, 4 + json.length);
  return body;
}

async function upscaleStart(request: UpscaleRequest, rgba: Uint8Array): Promise<number> {
  if (!inTauri) return (await demo()).mock.call('upscale_start', { request }) as Promise<number>;
  try {
    return await invoke<number>('upscale_start', upscaleBody(request, rgba));
  } catch (e) {
    throw new Error(typeof e === 'string' ? e : String(e));
  }
}

async function facesDetect(request: { width: number; height: number; frameMs: number }, rgba: Uint8Array): Promise<FaceIn[]> {
  if (!inTauri) throw new Error('Preview: native face recognition works in the real app.');
  try {
    return await invoke<FaceIn[]>('faces_detect', upscaleBody(request as unknown as UpscaleRequest, rgba));
  } catch (e) {
    throw new Error(typeof e === 'string' ? e : String(e));
  }
}

async function facesPoints(request: { width: number; height: number }, rgba: Uint8Array): Promise<[number, number][][]> {
  if (!inTauri) return [];
  try {
    return await invoke<[number, number][][]>('faces_points', upscaleBody({ ...request, frameMs: 0 } as unknown as UpscaleRequest, rgba));
  } catch (e) {
    throw new Error(typeof e === 'string' ? e : String(e));
  }
}

// ---- 3D photos (depth maps) ------------------------------------------------------------

export interface DepthInfo {
  available: boolean;
  /** Why not, in one sentence. */
  problem: string | null;
  folder: string | null;
  device: 'gpu' | 'cpu' | null;
  deviceKnown: boolean;
  /** ONNX Runtime comes from another pack. */
  sharedRuntime: boolean;
  /** The model in use: the chosen one, or the best installed when that isn't there. */
  model?: string | null;
  modelName?: string | null;
  /** The name its saved maps are kept under (a half-precision model shares them with the full one). */
  savedAs?: string | null;
  /** Pictures are sent at this size (square). */
  inputSide?: number;
  /** The detail actually used ('standard' for fixed-size models). */
  detail?: DepthDetail;
  /** The model takes any size (so "High detail" applies). */
  dynamic?: boolean;
  /** A video model: this many frames go in together. */
  frames?: number | null;
}

export type DepthDetail = 'standard' | 'high';

/** Real 3D (SHARP): an experiment that isn't part of the releases (sharp.rs). */
export interface SharpInfo {
  available: boolean;
  installed: boolean;
  problem: string | null;
  folder: string | null;
  side: number;
}

async function sharpEstimate(job: number, rgba: Uint8Array): Promise<Uint8Array> {
  if (!inTauri) throw new Error('Preview: SHARP works in the real app.');
  try {
    return new Uint8Array(await invoke<ArrayBuffer>('sharp_estimate', rawBody({ job }, rgba)));
  } catch (e) {
    throw new Error(typeof e === 'string' ? e : String(e));
  }
}

/** One depth model (Settings → 3D photos → Depth model). */
export interface DepthModel {
  id: string;
  name: string;
  model: string;
  /** Where the pack is, or where it goes. */
  folder: string | null;
  /** Its folder is there. */
  installed: boolean;
  /** Why it can't be used (null = ready). */
  problem: string | null;
  sizeBytes: number;
  /** Takes any size, so "High detail" applies. */
  dynamic: boolean;
  /** The download it comes in. */
  zip?: string | null;
  /** Half precision: only for a graphics card. */
  gpuOnly?: boolean;
  standardSide?: number;
  highSide?: number;
  licence?: string | null;
  /** Made for videos (several frames at once): offered for videos only. */
  video?: boolean;
}

/** A speed test: average ms per picture (warm-up not counted), where it ran, and how long loading took. */
export interface DepthBenchmark {
  ms: number;
  device: 'gpu' | 'cpu';
  loadMs: number;
  side?: number;
}

export interface DepthRequest {
  width: number;
  height: number;
  /** The chosen model ('' = the best installed) and detail. */
  model?: string;
  detail?: DepthDetail;
  /** Edge softening (1 = as designed, smaller = sharper). */
  soft?: number;
  /** For the picture on screen: it goes before what is asked for ahead. */
  urgent?: boolean;
}

/** A depth map: w × h bytes, 255 = nearest. It covers the whole picture (stretched to a square). */
export interface DepthMap {
  w: number;
  h: number;
  data: Uint8Array;
}

/** What depth_estimate sends back: width, height (u32 little-endian), then the bytes. */
export function parseDepth(buf: ArrayBuffer | Uint8Array): DepthMap {
  const b = buf instanceof Uint8Array ? buf : new Uint8Array(buf);
  if (b.length < 8) throw new Error('3D photos got something unexpected back.');
  const v = new DataView(b.buffer, b.byteOffset, b.byteLength);
  const w = v.getUint32(0, true);
  const h = v.getUint32(4, true);
  if (!w || !h || b.length !== 8 + w * h) throw new Error('3D photos got something unexpected back.');
  return { w, h, data: b.slice(8) };
}

/** (Timed for the timing panel: the 3D models share the graphics card with the window.) */
async function depthEstimate(request: DepthRequest, rgba: Uint8Array): Promise<DepthMap> {
  const t0 = performance.now();
  try {
    return await depthEstimateNow(request, rgba);
  } finally {
    noteCall('depth_estimate', performance.now() - t0);
  }
}
/** Several maps as `depth_estimate_many` / `subject_estimate_many` send them: u32 count, then each map. */
export function parseMaps(buf: ArrayBuffer | Uint8Array): DepthMap[] {
  const b = buf instanceof Uint8Array ? buf : new Uint8Array(buf);
  const dv = new DataView(b.buffer, b.byteOffset, b.byteLength);
  if (b.length < 4) throw new Error('The maps came back in an unexpected shape.');
  const n = dv.getUint32(0, true);
  const out: DepthMap[] = [];
  let o = 4;
  for (let i = 0; i < n; i++) {
    if (o + 8 > b.length) throw new Error('The maps came back in an unexpected shape.');
    const w = dv.getUint32(o, true);
    const h = dv.getUint32(o + 4, true);
    if (o + 8 + w * h > b.length) throw new Error('The maps came back in an unexpected shape.');
    out.push({ w, h, data: b.slice(o + 8, o + 8 + w * h) });
    o += 8 + w * h;
  }
  return out;
}

async function estimateMany(cmd: 'depth_estimate_many' | 'subject_estimate_many', request: DepthRequest | SubjectRequest, frames: Uint8Array[]): Promise<DepthMap[]> {
  const t0 = performance.now();
  try {
    if (!inTauri) {
      // The preview has no models: one frame at a time through its pretend ones.
      const d = await demo();
      const out: DepthMap[] = [];
      for (const f of frames) out.push(cmd === 'depth_estimate_many' ? await d.mockDepth(request.width, request.height, f) : await d.mockSubject(request.width, request.height, f));
      return out;
    }
    const all = new Uint8Array(frames.reduce((n, f) => n + f.length, 0));
    let o = 0;
    for (const f of frames) {
      all.set(f, o);
      o += f.length;
    }
    try {
      const maps = parseMaps(await invoke<ArrayBuffer>(cmd, upscaleBody({ ...request, count: frames.length } as unknown as UpscaleRequest, all)));
      if (maps.length !== frames.length) throw new Error('The maps came back in an unexpected shape.');
      return maps;
    } catch (e) {
      throw new Error(typeof e === 'string' ? e : e instanceof Error ? e.message : String(e));
    }
  } finally {
    noteCall(cmd, performance.now() - t0);
  }
}

async function depthEstimateNow(request: DepthRequest, rgba: Uint8Array): Promise<DepthMap> {
  if (!inTauri) return (await demo()).mockDepth(request.width, request.height, rgba);
  try {
    return parseDepth(await invoke<ArrayBuffer>('depth_estimate', upscaleBody(request as unknown as UpscaleRequest, rgba)));
  } catch (e) {
    throw new Error(typeof e === 'string' ? e : String(e));
  }
}

// ---- subject effects (subject outlines) -------------------------------------------------

export interface SubjectInfo {
  available: boolean;
  /** Why not, in one sentence. */
  problem: string | null;
  folder: string | null;
  device: 'gpu' | 'cpu' | null;
  deviceKnown: boolean;
  /** The model in use: the chosen one, or the best installed when that isn't there. */
  model?: string | null;
  modelName?: string | null;
  /** The name its saved outlines are kept under (a half-precision model shares them with the full one). */
  savedAs?: string | null;
  /** Pictures are sent at this size (square). */
  inputSide?: number;
}

/** One subject outline model ('birefnet-lite' Fast, 'birefnet' Best). */
export interface SubjectModel {
  id: string;
  name: string;
  model: string;
  folder: string | null;
  installed: boolean;
  problem: string | null;
  sizeBytes: number;
  zip?: string | null;
  inputSide?: number;
  licence?: string | null;
  /** Half precision: only for a graphics card. */
  gpuOnly?: boolean;
}

export interface SubjectBenchmark {
  ms: number;
  device: 'gpu' | 'cpu';
  loadMs: number;
  side?: number;
}

export interface SubjectRequest {
  width: number;
  height: number;
  /** The chosen model ('' = the best installed). */
  model?: string;
  /** For the picture on screen: it goes before what is asked for ahead. */
  urgent?: boolean;
}

/** A subject outline: w × h bytes, 255 = the subject. It covers the whole picture (stretched to a square). */
export type SubjectMask = DepthMap;

/** What subject_estimate sends back: width, height (u32 little-endian), then the mask bytes. */
export function parseSubject(buf: ArrayBuffer | Uint8Array): SubjectMask {
  try {
    return parseDepth(buf);
  } catch {
    throw new Error('The subject outline came back in an unexpected shape.');
  }
}

/** (Timed for the timing panel: the 3D models share the graphics card with the window.) */
async function subjectEstimate(request: SubjectRequest, rgba: Uint8Array): Promise<SubjectMask> {
  const t0 = performance.now();
  try {
    return await subjectEstimateNow(request, rgba);
  } finally {
    noteCall('subject_estimate', performance.now() - t0);
  }
}
async function subjectEstimateNow(request: SubjectRequest, rgba: Uint8Array): Promise<SubjectMask> {
  if (!inTauri) return (await demo()).mockSubject(request.width, request.height, rgba);
  try {
    return parseSubject(await invoke<ArrayBuffer>('subject_estimate', upscaleBody(request as unknown as UpscaleRequest, rgba)));
  } catch (e) {
    throw new Error(typeof e === 'string' ? e : String(e));
  }
}

export type UpscaleListener = { progress: (p: UpscaleProgress) => void; done: (d: UpscaleDone) => void };

/** Upscale events (in the browser preview, a pretend run). */
export function onUpscale(cb: UpscaleListener): () => void {
  if (!inTauri) {
    mockUpscaleListeners.add(cb);
    return () => mockUpscaleListeners.delete(cb);
  }
  const a = listen<UpscaleProgress>('upscale-progress', (e) => cb.progress(e.payload));
  const b = listen<UpscaleDone>('upscale-done', (e) => cb.done(e.payload));
  return () => {
    a.then((u) => u());
    b.then((u) => u());
  };
}

// ---- Layered 3D: filling in the background behind the subject --------------------------------

export interface InpaintInfo {
  available: boolean;
  problem: string | null;
  folder: string | null;
  device: 'gpu' | 'cpu' | null;
  deviceKnown: boolean;
  model?: string | null;
  modelName?: string | null;
  /** Pictures are sent at this size (square, typically 512). */
  inputSide?: number;
}

/** One background fill model ('migan' MI-GAN, 'lama' LaMa). */
export interface InpaintModel {
  id: string;
  name: string;
  model: string;
  folder: string | null;
  installed: boolean;
  problem: string | null;
  sizeBytes: number;
  zip?: string | null;
  inputSide?: number;
  licence?: string | null;
}

export interface InpaintBenchmark {
  ms: number;
  device: 'gpu' | 'cpu';
  loadMs: number;
  side?: number;
}

export interface InpaintRequest {
  width: number;
  height: number;
  model?: string;
  /** For the picture on screen (else what is asked for ahead lets those go first). */
  urgent?: boolean;
}

/** A picture's pixels: w × h × 4 bytes (RGBA). */
export interface Rgba {
  w: number;
  h: number;
  data: Uint8Array;
}

/** What inpaint_estimate sends back: width, height (u32 little-endian), then the RGBA bytes. */
export function parseRgba(buf: ArrayBuffer | Uint8Array): Rgba {
  const b = buf instanceof Uint8Array ? buf : new Uint8Array(buf);
  const bad = () => new Error('The background fill came back in an unexpected shape.');
  if (b.length < 8) throw bad();
  const v = new DataView(b.buffer, b.byteOffset, b.byteLength);
  const w = v.getUint32(0, true);
  const h = v.getUint32(4, true);
  if (!w || !h || b.length !== 8 + w * h * 4) throw bad();
  return { w, h, data: b.slice(8) };
}

/** (Timed for the timing panel: the 3D models share the graphics card with the window.) */
async function inpaintEstimate(request: InpaintRequest, rgba: Uint8Array, mask: Uint8Array): Promise<Rgba> {
  const t0 = performance.now();
  try {
    return await inpaintEstimateNow(request, rgba, mask);
  } finally {
    noteCall('inpaint_estimate', performance.now() - t0);
  }
}
async function inpaintEstimateNow(request: InpaintRequest, rgba: Uint8Array, mask: Uint8Array): Promise<Rgba> {
  const both = new Uint8Array(rgba.length + mask.length);
  both.set(rgba, 0);
  both.set(mask, rgba.length);
  if (!inTauri) return (await demo()).mockInpaint(request, rgba, mask);
  try {
    return parseRgba(await invoke<ArrayBuffer>('inpaint_estimate', rawBody(request as unknown as Record<string, unknown>, both)));
  } catch (e) {
    throw new Error(typeof e === 'string' ? e : String(e));
  }
}

// ---- saved depth maps and outlines (pictures only) -----------------------------------------------

/** Saved 3D data: depth maps and outlines, and the 3D layers made from them (plate.ts). */
/** 'track': a video's or GIF's prepared 3D (track3d.ts). */
export type DerivedKind = 'depth' | 'outline' | 'plate' | 'fore' | 'track';

/** What is saved for some pictures, for one kind and model (the model's name carries its settings). */
export interface DerivedGroup {
  kind: DerivedKind;
  model: string;
  count: number;
  bytes: number;
}

/** Pictures sorted by what the face scan found (a hidden face counts; a poor face isn't a good one). */
export interface FaceSplit {
  withFaces: number[];
  noFaces: number[];
  onlyPoor: number[];
  /** Not scanned for faces yet (never counted as faceless). */
  unscanned: number[];
  /** Couldn't be read (nothing to wait for; never counted as faceless). */
  failed?: number[];
}

export interface DerivedStats {
  depthCount: number;
  depthBytes: number;
  outlineCount: number;
  outlineBytes: number;
  /** Saved 3D layers (background plates and subject layers). */
  layerCount?: number;
  layerBytes?: number;
  /** Videos and GIFs with prepared 3D, and the space it all takes. */
  trackCount?: number;
  trackBytes?: number;
}

async function video3dRead(id: number, max: number): Promise<Uint8Array> {
  let b: ArrayBuffer | Uint8Array;
  if (!inTauri) b = (await (await demo()).mock.call('video3d_read', { id, max })) as Uint8Array;
  else {
    try {
      b = await invoke<ArrayBuffer>('video3d_read', { id, max });
    } catch (e) {
      throw new Error(typeof e === 'string' ? e : String(e));
    }
  }
  return b instanceof Uint8Array ? b : new Uint8Array(b);
}

async function derivedGet(item: number, kind: DerivedKind, model: string): Promise<Uint8Array | null> {
  let b: ArrayBuffer | Uint8Array | null;
  if (!inTauri) b = (await (await demo()).mock.call('derived_get', { item, kind, model })) as Uint8Array;
  else {
    try {
      b = await invoke<ArrayBuffer>('derived_get', { item, kind, model });
    } catch (e) {
      throw new Error(typeof e === 'string' ? e : String(e));
    }
  }
  const u = b instanceof Uint8Array ? b : b ? new Uint8Array(b) : null;
  return u && u.length ? u : null;
}

/** A depth map or outline as depth_estimate / subject_estimate send it: width, height (u32 little-endian), then the bytes. */
export function mapBytes(m: DepthMap): Uint8Array {
  const b = new Uint8Array(8 + m.data.length);
  const v = new DataView(b.buffer);
  v.setUint32(0, m.w, true);
  v.setUint32(4, m.h, true);
  b.set(m.data, 8);
  return b;
}
