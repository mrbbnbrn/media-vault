//! Commands for the library itself: folders and items (making, renaming,
//! moving, the trash and deleting for good), favourites, weights, covers and
//! banners, bookmarks, tags and saved searches, notes, the player's resume
//! point, and organising (free and real copies, merging folders, folder
//! order, tag management, folder suggestions). Space freed by deleting for
//! good is reclaimed here too (reclaim_soon).

use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use vault_core::{ObjectId, ObjectKind};

use crate::util::whole;
use crate::{Shared, blocking, edit_db, note_db, read_db, sess, timed_db};
use crate::{analyse, banner, extras, import, leftout, library, organize, session, storage, strays, throttle, thumbpages};

#[tauri::command]
pub(crate) async fn library_folders(state: State<'_, Shared>) -> Result<Vec<library::FolderCard>, String> {
    read_db(state.inner(), library::all_folders).await
}

/// What the library needs to show a page, in one call instead of three: every
/// folder card, every tag, and (for a folder page) its items. With
/// `focus_here`, background work also does this folder's items first (what
/// set_focus would do in a fourth call).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LibraryPage {
    #[serde(serialize_with = "as_list")]
    folders: Arc<Vec<library::FolderCard>>,
    tags: Vec<library::TagCount>,
    items: Option<library::Rows>,
}

/// (The cards themselves are kept in memory: not copied to be sent.)
fn as_list<S: serde::Serializer>(cards: &Arc<Vec<library::FolderCard>>, to: S) -> Result<S::Ok, S::Error> {
    cards.as_slice().serialize(to)
}

#[tauri::command]
pub(crate) async fn library_page(state: State<'_, Shared>, filter: Option<library::ItemFilter>, focus_here: Option<bool>) -> Result<LibraryPage, String> {
    let page = read_db(state.inner(), move |c| {
        let items = match &filter {
            Some(f) => Some(library::Rows(library::query_items(c, f)?)),
            None => None,
        };
        let folder = filter.as_ref().and_then(|f| f.folder.flatten());
        Ok((LibraryPage { folders: library::kept_folders(c)?, tags: library::all_tags(c)?, items }, folder))
    })
    .await?;
    let (page, folder) = page;
    if focus_here.unwrap_or(false)
        && let Some(items) = &page.items
    {
        crate::focus::set(Some(crate::focus::Focus { folder, in_folder: true, ids: items.0.iter().take(300).map(|i| i.id).collect() }));
        analyse::kick();
    }
    Ok(page)
}

/// How far a batch got: the first `done` steps happened; `error` is why the
/// next one couldn't (None = all done).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BatchDone {
    done: usize,
    error: Option<String>,
}

/// Several folders moved at once (each to its own new parent), one save. Stops
/// at the first one that can't move; the ones before it stay moved.
#[tauri::command]
pub(crate) async fn move_folders(state: State<'_, Shared>, moves: Vec<(i64, Option<i64>)>) -> Result<BatchDone, String> {
    edit_db(state.inner(), move |c| {
        for (i, (id, parent)) in moves.into_iter().enumerate() {
            if let Err(e) = library::move_folder(c, id, parent) {
                return Ok(BatchDone { done: i, error: Some(e) });
            }
        }
        Ok(BatchDone { done: usize::MAX, error: None })
    })
    .await
}

/// Several folders to the trash at once (all or none), one save. Returns how many items went with them.
#[tauri::command]
pub(crate) async fn delete_folders(state: State<'_, Shared>, ids: Vec<i64>) -> Result<i64, String> {
    edit_db(state.inner(), move |c| library::trash_folders(c, &ids)).await
}

/// Several folders back from the trash at once (all or none; those deleted for good are passed over), one save. Returns how many are there.
#[tauri::command]
pub(crate) async fn restore_folders(state: State<'_, Shared>, ids: Vec<i64>) -> Result<usize, String> {
    edit_db(state.inner(), move |c| whole(c, |c| library::restore_folders(c, &ids))).await
}

#[tauri::command]
pub(crate) async fn folder_view(
    state: State<'_, Shared>,
    folder: Option<i64>,
) -> Result<library::FolderView, String> {
    read_db(state.inner(), move |c| library::folder_view(c, folder)).await
}

#[tauri::command]
pub(crate) async fn query_items(
    state: State<'_, Shared>,
    filter: library::ItemFilter,
) -> Result<library::Rows, String> {
    read_db(state.inner(), move |c| library::query_items(c, &filter).map(library::Rows)).await
}

/// How many items that would be (the page without its filter: "12 of 340").
#[tauri::command]
pub(crate) async fn count_items(state: State<'_, Shared>, filter: library::ItemFilter) -> Result<i64, String> {
    read_db(state.inner(), move |c| library::count_items(c, &filter)).await
}

#[tauri::command]
pub(crate) async fn get_item(state: State<'_, Shared>, id: i64) -> Result<library::Item, String> {
    read_db(state.inner(), move |c| library::get_item(c, id)).await
}

/// Several items by number, in the order asked (gone ones and those in the trash are left out).
#[tauri::command]
pub(crate) async fn items_by_ids(state: State<'_, Shared>, ids: Vec<i64>) -> Result<Vec<library::Item>, String> {
    read_db(state.inner(), move |c| {
        let mut found: std::collections::HashMap<i64, library::Item> = library::items_by_ids(c, &ids)?.into_iter().map(|i| (i.id, i)).collect();
        Ok(ids.iter().filter_map(|id| found.remove(id)).collect())
    })
    .await
}

#[tauri::command]
pub(crate) async fn create_folder(
    state: State<'_, Shared>,
    parent: Option<i64>,
    name: String,
) -> Result<i64, String> {
    edit_db(state.inner(), move |c| {
        library::create_folder(c, parent, &name)
    })
    .await
}

#[tauri::command]
pub(crate) async fn rename_folder(state: State<'_, Shared>, id: i64, name: String) -> Result<(), String> {
    edit_db(state.inner(), move |c| library::rename_folder(c, id, &name)).await
}

#[tauri::command]
pub(crate) async fn rename_many(state: State<'_, Shared>, folders: Vec<(i64, String)>, items: Vec<(i64, String)>) -> Result<(), String> {
    edit_db(state.inner(), move |c| library::rename_many(c, &folders, &items)).await
}

#[tauri::command]
pub(crate) async fn move_folder(state: State<'_, Shared>, id: i64, parent: Option<i64>) -> Result<(), String> {
    edit_db(state.inner(), move |c| library::move_folder(c, id, parent)).await
}

/// Delete rows for good, and their stored files: how many originals went, and whether anything did.
pub(crate) fn delete_for_good(s: &session::Session, f: impl FnOnce(&rusqlite::Connection) -> Result<library::Orphans, String>) -> Result<(usize, bool), String> {
    let orphans = timed_db(s, f)?;
    import::remove_objects(s, &orphans)?;
    Ok((orphans.media.len(), !orphans.media.is_empty() || !orphans.thumbs.is_empty()))
}

/// Deletions are saved right away, and the encrypted files go with that save
/// (`import::remove_objects`), so a crash can never leave the library
/// pointing at missing files, nor files without an item.
async fn delete_and_clean(
    inner: &Shared,
    f: impl FnOnce(&rusqlite::Connection) -> Result<library::Orphans, String> + Send + 'static,
) -> Result<usize, String> {
    let s = sess(inner)?;
    let s2 = s.clone();
    let n = blocking(move || delete_for_good(&s, f)).await?;
    if n.1 {
        reclaim_soon(inner.clone(), s2);
    }
    Ok(n.0)
}

/// Things put in the trash over 30 days ago go for good (after each unlock).
/// A small part at a time with the library let go in between, so the window
/// comes first; their stored files are removed once the library without them
/// is saved. Returns whether anything went.
pub(crate) fn purge_old_trash(s: &session::Session) -> Result<bool, String> {
    /// Items deleted for good in one go.
    const PART: usize = 100;
    let cutoff = strays::purge_cutoff(&s.db());
    let mut any = false;
    if !strays::trash_is_held(&s.db()) {
        crate::second::rescue_trash(s, cutoff)?;
    }
    while !s.is_closed() {
        // (After an older library was used, its trash isn't emptied for a while: strays.rs.
        // Asked each time, in one go with the deleting: a backup may just have been put back.)
        let Some(gone) = timed_db(s, |c| if strays::trash_is_held(c) { Ok(None) } else { library::purge_some(c, cutoff, PART) })? else { break };
        any = true;
        let ids = |v: &[String]| v.iter().filter_map(|x| ObjectId::from_hex(x).ok()).collect::<Vec<_>>();
        let thumbs = ids(&gone.thumbs);
        // Thumbnail pages holding a copy of one of these thumbnails go too.
        thumbpages::drop_pages_holding(s, &thumbs);
        for id in ids(&gone.media) {
            s.delete_after_save(ObjectKind::Media, id);
        }
        for id in thumbs {
            s.delete_after_save(ObjectKind::Thumbnail, id);
        }
        s.mark_dirty_bg();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    if any && !s.is_closed() {
        s.save()?;
    }
    Ok(any)
}

/// A few seconds after deleting for good, the space is reclaimed in the
/// background (see `storage::reclaim_soon`).
pub(crate) fn reclaim_soon(inner: Shared, s: Arc<session::Session>) {
    storage::reclaim_soon(inner, s, std::time::Duration::from_secs(4));
}

/// "Delete" puts things in the trash; they can be restored for 30 days.
#[tauri::command]
pub(crate) async fn delete_folder(state: State<'_, Shared>, id: i64) -> Result<i64, String> {
    edit_db(state.inner(), move |c| library::trash_folder(c, id)).await
}

#[tauri::command]
pub(crate) async fn delete_items(state: State<'_, Shared>, ids: Vec<i64>) -> Result<i64, String> {
    edit_db(state.inner(), move |c| library::trash_items(c, &ids)).await
}

#[tauri::command]
pub(crate) async fn restore_items(state: State<'_, Shared>, ids: Vec<i64>) -> Result<library::Restored, String> {
    edit_db(state.inner(), move |c| library::restore_items(c, &ids)).await
}

#[tauri::command]
pub(crate) async fn restore_folder(state: State<'_, Shared>, id: i64) -> Result<(), String> {
    edit_db(state.inner(), move |c| library::restore_folder(c, id)).await
}

#[tauri::command]
pub(crate) async fn trash_view(state: State<'_, Shared>) -> Result<library::TrashView, String> {
    read_db(state.inner(), library::trash_view).await
}

#[tauri::command]
pub(crate) async fn delete_forever(state: State<'_, Shared>, ids: Vec<i64>) -> Result<usize, String> {
    delete_and_clean(state.inner(), move |c| library::delete_forever(c, &ids)).await
}

/// What is inside a folder in the trash.
#[tauri::command]
pub(crate) async fn trash_folder_items(state: State<'_, Shared>, id: i64) -> Result<Vec<library::Item>, String> {
    read_db(state.inner(), move |c| library::trash_folder_items(c, id)).await
}

#[tauri::command]
pub(crate) async fn delete_folder_forever(state: State<'_, Shared>, id: i64) -> Result<usize, String> {
    delete_and_clean(state.inner(), move |c| {
        library::delete_folder_forever(c, id)
    })
    .await
}

#[tauri::command]
pub(crate) async fn empty_trash(state: State<'_, Shared>) -> Result<usize, String> {
    delete_and_clean(state.inner(), library::empty_trash).await
}

#[tauri::command]
pub(crate) async fn set_pinned(state: State<'_, Shared>, id: i64, on: bool) -> Result<(), String> {
    edit_db(state.inner(), move |c| library::set_pinned(c, id, on)).await
}

#[tauri::command]
pub(crate) async fn set_folder_look(
    state: State<'_, Shared>,
    id: i64,
    color: Option<String>,
    emoji: Option<String>,
) -> Result<(), String> {
    edit_db(state.inner(), move |c| {
        library::set_folder_look(c, id, color.as_deref(), emoji.as_deref())
    })
    .await
}

#[tauri::command]
pub(crate) async fn library_stats(state: State<'_, Shared>) -> Result<extras::Stats, String> {
    read_db(state.inner(), extras::stats).await
}

#[tauri::command]
pub(crate) async fn mark_viewed(state: State<'_, Shared>, id: i64) -> Result<(), String> {
    note_db(state.inner(), move |c| extras::mark_viewed(c, id)).await
}

/// "Clear this list" in Recently viewed (`ids`: only these; `everything`: view
/// counts and where videos were left off too). Returns what was there, for undo.
#[tauri::command]
pub(crate) async fn viewed_forget(state: State<'_, Shared>, ids: Option<Vec<i64>>, everything: bool) -> Result<Vec<extras::Viewed>, String> {
    edit_db(state.inner(), move |c| extras::forget_viewed(c, ids.as_deref(), everything)).await
}

#[tauri::command]
pub(crate) async fn viewed_restore(state: State<'_, Shared>, was: Vec<extras::Viewed>) -> Result<(), String> {
    edit_db(state.inner(), move |c| extras::restore_viewed(c, &was)).await
}

/// "Leave out of the river, picks and memories" (subfolders too), or back in (leftout.rs).
#[tauri::command]
pub(crate) async fn leave_out_folders(state: State<'_, Shared>, folders: Vec<i64>, out: bool) -> Result<(), String> {
    edit_db(state.inner(), move |c| leftout::set(c, &folders, out)).await
}

#[tauri::command]
pub(crate) async fn random_journey(state: State<'_, Shared>) -> Result<Option<extras::Pick>, String> {
    read_db(state.inner(), extras::random_journey).await
}

#[tauri::command]
pub(crate) async fn todays_pick(state: State<'_, Shared>, day: i64) -> Result<Option<library::Item>, String> {
    read_db(state.inner(), move |c| extras::todays_pick(c, day)).await
}

#[tauri::command]
pub(crate) async fn folder_samples(state: State<'_, Shared>, folder: i64, n: i64) -> Result<Vec<i64>, String> {
    read_db(state.inner(), move |c| extras::folder_samples(c, folder, n)).await
}

#[tauri::command]
pub(crate) async fn bookmarks(state: State<'_, Shared>, media: i64) -> Result<Vec<extras::Bookmark>, String> {
    read_db(state.inner(), move |c| extras::bookmarks(c, media)).await
}

#[tauri::command]
pub(crate) async fn add_bookmark(
    state: State<'_, Shared>,
    media: i64,
    position_ms: i64,
    note: String,
) -> Result<i64, String> {
    edit_db(state.inner(), move |c| {
        extras::add_bookmark(c, media, position_ms, &note)
    })
    .await
}

#[tauri::command]
pub(crate) async fn update_bookmark(
    state: State<'_, Shared>,
    id: i64,
    position_ms: i64,
    note: String,
) -> Result<(), String> {
    edit_db(state.inner(), move |c| {
        extras::update_bookmark(c, id, position_ms, &note)
    })
    .await
}

#[tauri::command]
pub(crate) async fn delete_bookmark(state: State<'_, Shared>, id: i64) -> Result<(), String> {
    edit_db(state.inner(), move |c| extras::delete_bookmark(c, id)).await
}

#[tauri::command]
pub(crate) async fn move_items(
    state: State<'_, Shared>,
    ids: Vec<i64>,
    folder: Option<i64>,
) -> Result<usize, String> {
    edit_db(state.inner(), move |c| library::move_items(c, &ids, folder)).await
}

#[tauri::command]
pub(crate) async fn set_favourite(state: State<'_, Shared>, ids: Vec<i64>, on: bool) -> Result<(), String> {
    edit_db(state.inner(), move |c| library::set_favourite(c, &ids, on)).await
}

#[tauri::command]
pub(crate) async fn set_weight(state: State<'_, Shared>, ids: Vec<i64>, weight: f64) -> Result<(), String> {
    edit_db(state.inner(), move |c| library::set_weight(c, &ids, weight)).await
}

#[tauri::command]
pub(crate) async fn set_cover(
    state: State<'_, Shared>,
    folder: i64,
    media: Option<i64>,
) -> Result<(), String> {
    edit_db(state.inner(), move |c| library::set_cover(c, folder, media)).await
}

// ---- cover framing (begin) ----
/// The hand-set framing of a folder's cover; `pos` None = automatic again.
#[tauri::command]
pub(crate) async fn set_cover_frame(state: State<'_, Shared>, folder: i64, media: Option<i64>, pos: Option<library::CoverPos>) -> Result<(), String> {
    edit_db(state.inner(), move |c| library::set_cover_frame(c, folder, media, pos)).await
}
// ---- cover framing (end) ----

// ---- folder banners (begin) ----
#[tauri::command]
pub(crate) async fn folder_banner(state: State<'_, Shared>, folder: i64) -> Result<Option<banner::Banner>, String> {
    read_db(state.inner(), move |c| banner::get(c, folder)).await
}

#[tauri::command]
pub(crate) async fn set_banner(state: State<'_, Shared>, folder: i64, media: Option<i64>, y: Option<f64>) -> Result<(), String> {
    edit_db(state.inner(), move |c| banner::set(c, folder, media, y)).await
}
// ---- folder banners (end) ----

#[tauri::command]
pub(crate) async fn all_tags(state: State<'_, Shared>) -> Result<Vec<library::TagCount>, String> {
    read_db(state.inner(), library::all_tags).await
}

/// The tags of several items: which, and on how many of them.
#[tauri::command]
pub(crate) async fn tags_of_items(state: State<'_, Shared>, ids: Vec<i64>) -> Result<library::TagsOn, String> {
    read_db(state.inner(), move |c| library::tags_of_items(c, &ids)).await
}

#[tauri::command]
pub(crate) async fn tag_items(
    state: State<'_, Shared>,
    ids: Vec<i64>,
    tags: Vec<String>,
) -> Result<Vec<(String, Vec<i64>)>, String> {
    edit_db(state.inner(), move |c| library::tag_items(c, &ids, &tags)).await
}

#[tauri::command]
pub(crate) async fn untag_items(
    state: State<'_, Shared>,
    ids: Vec<i64>,
    tag: String,
) -> Result<Vec<i64>, String> {
    edit_db(state.inner(), move |c| library::untag_items(c, &ids, &tag)).await
}

#[tauri::command]
pub(crate) async fn tag_folder(
    state: State<'_, Shared>,
    folder: i64,
    tags: Vec<String>,
) -> Result<Vec<String>, String> {
    edit_db(state.inner(), move |c| {
        library::tag_folder(c, folder, &tags)
    })
    .await
}

#[tauri::command]
pub(crate) async fn untag_folder(state: State<'_, Shared>, folder: i64, tag: String) -> Result<(), String> {
    edit_db(state.inner(), move |c| {
        library::untag_folder(c, folder, &tag)
    })
    .await
}

#[tauri::command]
pub(crate) async fn list_named(state: State<'_, Shared>, kind: String) -> Result<Vec<library::Named>, String> {
    read_db(state.inner(), move |c| library::list_named(c, &kind)).await
}

#[tauri::command]
pub(crate) async fn save_named(
    state: State<'_, Shared>,
    kind: String,
    item: library::Named,
) -> Result<i64, String> {
    edit_db(state.inner(), move |c| library::save_named(c, &kind, &item)).await
}

#[tauri::command]
pub(crate) async fn delete_named(state: State<'_, Shared>, kind: String, id: i64) -> Result<(), String> {
    edit_db(state.inner(), move |c| library::delete_named(c, &kind, id)).await
}

#[tauri::command]
pub(crate) async fn extract_folder(state: State<'_, Shared>, id: i64) -> Result<library::Extracted, String> {
    edit_db(state.inner(), move |c| library::extract_folder(c, id)).await
}

#[tauri::command]
pub(crate) async fn unextract_folder(state: State<'_, Shared>, id: i64, extracted: library::Extracted) -> Result<(), String> {
    edit_db(state.inner(), move |c| library::unextract_folder(c, id, &extracted)).await
}

/// Where a video was left off (None = from the start). Background save.
#[tauri::command]
pub(crate) async fn set_resume(state: State<'_, Shared>, id: i64, ms: Option<i64>) -> Result<(), String> {
    note_db(state.inner(), move |c| library::set_resume(c, id, ms)).await
}

// ---- organising: free copies, real copies, merging, order, tags, notes ---------------------

#[tauri::command]
pub(crate) async fn free_copy(state: State<'_, Shared>, ids: Vec<i64>, folder: Option<i64>) -> Result<Vec<i64>, String> {
    edit_db(state.inner(), move |c| organize::free_copy(c, &ids, folder)).await
}

#[tauri::command]
pub(crate) async fn item_copies(state: State<'_, Shared>, id: i64) -> Result<Vec<library::Item>, String> {
    read_db(state.inner(), move |c| organize::copies_of(c, id)).await
}

#[tauri::command]
pub(crate) async fn free_copies_of(state: State<'_, Shared>, ids: Vec<i64>) -> Result<Vec<(i64, Vec<library::Item>)>, String> {
    read_db(state.inner(), move |c| organize::free_copies_of(c, &ids)).await
}

#[tauri::command]
pub(crate) async fn promote_copy(state: State<'_, Shared>, old: i64, new: i64) -> Result<organize::Links, String> {
    edit_db(state.inner(), move |c| organize::promote(c, old, new)).await
}

#[tauri::command]
pub(crate) async fn restore_links(state: State<'_, Shared>, links: organize::Links) -> Result<(), String> {
    edit_db(state.inner(), move |c| organize::restore_links(c, &links)).await
}

/// Copies are made one after the other (a second Ctrl+V waits for the first).
static COPY_TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Real copies (Ctrl+C / Ctrl+V): the task "copy", which can be stopped.
/// "copy-progress" (organize.rs) while it works, then "copy-done" {failed, cancelled}.
#[tauri::command]
pub(crate) async fn copy_into(
    app: AppHandle,
    state: State<'_, Shared>,
    ids: Vec<i64>,
    folders: Vec<i64>,
    target: Option<i64>,
) -> Result<organize::Copied, String> {
    let s = sess(state.inner())?;
    let inner = state.inner().clone();
    blocking(move || {
        let _turn = COPY_TURN.lock().unwrap_or_else(|e| e.into_inner());
        let cancel = crate::begin_task(&inner, "copy")?;
        let mut t = throttle::Throttle::new();
        let out = organize::copy_into(&s, &ids, &folders, target, &cancel, &mut |p| {
            if t.ready(p.done == p.total) {
                let _ = app.emit("copy-progress", p);
            }
        });
        inner.tasks.lock().unwrap_or_else(|e| e.into_inner()).remove("copy");
        let (failed, cancelled) = out.as_ref().map_or((true, false), |c| (c.error.is_some(), c.cancelled));
        let _ = app.emit("copy-done", serde_json::json!({ "failed": failed, "cancelled": cancelled }));
        let out = out?;
        s.save_soon();
        Ok(out)
    })
    .await
}

#[tauri::command]
pub(crate) async fn merge_plan(state: State<'_, Shared>, target: i64, sources: Vec<i64>) -> Result<Vec<Vec<library::Item>>, String> {
    read_db(state.inner(), move |c| organize::merge_plan(c, target, &sources)).await
}

#[tauri::command]
pub(crate) async fn merge_folders(state: State<'_, Shared>, target: i64, sources: Vec<i64>, trash: Vec<i64>) -> Result<organize::Merged, String> {
    // If one part of it fails, all of it is undone.
    edit_db(state.inner(), move |c| whole(c, |c| organize::merge(c, target, &sources, &trash))).await
}

#[tauri::command]
pub(crate) async fn unmerge_folders(state: State<'_, Shared>, merged: organize::Merged) -> Result<(), String> {
    edit_db(state.inner(), move |c| whole(c, |c| organize::unmerge(c, &merged))).await
}

#[tauri::command]
pub(crate) async fn set_folder_order(state: State<'_, Shared>, ids: Vec<i64>) -> Result<Vec<(i64, i64)>, String> {
    edit_db(state.inner(), move |c| organize::set_order(c, &ids)).await
}

#[tauri::command]
pub(crate) async fn restore_folder_order(state: State<'_, Shared>, before: Vec<(i64, i64)>) -> Result<(), String> {
    edit_db(state.inner(), move |c| organize::restore_order(c, &before)).await
}

#[tauri::command]
pub(crate) async fn tag_list(state: State<'_, Shared>) -> Result<Vec<organize::TagInfo>, String> {
    read_db(state.inner(), organize::tag_list).await
}

#[tauri::command]
pub(crate) async fn rename_tag(state: State<'_, Shared>, old: String, new: String) -> Result<organize::TagUse, String> {
    edit_db(state.inner(), move |c| organize::rename_tag(c, &old, &new)).await
}

#[tauri::command]
pub(crate) async fn delete_tag(state: State<'_, Shared>, name: String) -> Result<organize::TagUse, String> {
    edit_db(state.inner(), move |c| organize::delete_tag(c, &name)).await
}

#[tauri::command]
pub(crate) async fn restore_tag(state: State<'_, Shared>, before: organize::TagUse, current: Option<String>) -> Result<(), String> {
    edit_db(state.inner(), move |c| organize::restore_tag(c, &before, current.as_deref())).await
}

#[tauri::command]
pub(crate) async fn set_tag_color(state: State<'_, Shared>, name: String, color: Option<String>) -> Result<Option<String>, String> {
    edit_db(state.inner(), move |c| organize::set_tag_color(c, &name, color.as_deref())).await
}

#[tauri::command]
pub(crate) async fn set_note(state: State<'_, Shared>, folder: bool, id: i64, note: Option<String>) -> Result<Option<String>, String> {
    edit_db(state.inner(), move |c| organize::set_note(c, folder, id, note.as_deref())).await
}

#[tauri::command]
pub(crate) async fn folder_note(state: State<'_, Shared>, id: i64) -> Result<Option<String>, String> {
    read_db(state.inner(), move |c| organize::folder_note(c, id)).await
}

#[tauri::command]
pub(crate) async fn continue_watching(state: State<'_, Shared>) -> Result<Vec<library::Item>, String> {
    read_db(state.inner(), organize::continue_watching).await
}

#[tauri::command]
pub(crate) async fn suggest_folders(state: State<'_, Shared>, item: i64) -> Result<Vec<organize::Suggestion>, String> {
    read_db(state.inner(), move |c| organize::suggest(c, item)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_trash_goes_with_its_stored_files_but_never_a_shared_one() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        let add = |name: &str| import::add_bytes(&s, None, name, name.as_bytes()).unwrap();
        let old: Vec<i64> = (0..250).map(|i| add(&format!("old{i}.jpg"))).collect();
        let (shared, fresh, live) = (add("shared.jpg"), add("fresh.jpg"), add("live.jpg"));
        let copy = organize::free_copy(&s.db(), &[shared], None).unwrap()[0];
        library::trash_items(&s.db(), &old).unwrap();
        library::trash_items(&s.db(), &[shared]).unwrap();
        s.db().execute("UPDATE media SET deleted_at = 1000 WHERE deleted_at IS NOT NULL", []).unwrap();
        library::trash_items(&s.db(), &[fresh]).unwrap();
        let count = || s.vault().list_objects(ObjectKind::Media).unwrap().len();
        assert_eq!(count(), 253);
        assert_eq!(purge_old_trash(&s), Ok(true));
        assert_eq!(count(), 3, "the shared file, the fresh one and the live one");
        for id in [copy, fresh, live] {
            let oid: String = s.db().query_row("SELECT object_id FROM media WHERE id = ?", [id], |r| r.get(0)).unwrap();
            s.vault().read_object(ObjectKind::Media, &ObjectId::from_hex(&oid).unwrap()).unwrap();
        }
        assert_eq!(purge_old_trash(&s), Ok(false));
        // Saved: opening it again shows the same.
        if s.is_dirty() {
            s.save().unwrap();
        }
        let path = s.info().path;
        drop(s);
        let s = session::unlock(&path, "long enough pw").unwrap();
        let n: i64 = s.db().query_row("SELECT COUNT(*) FROM media", [], |r| r.get(0)).unwrap();
        assert_eq!((n, s.vault().list_objects(ObjectKind::Media).unwrap().len()), (3, 3));
    }
}
