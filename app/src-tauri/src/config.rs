//! App-level settings, stored as a small JSON file.
//!
//! Lives in `data/config.json` next to MediaVault.exe when that folder is
//! writable (portable mode), otherwise in the user's app-data folder.
//! Holds nothing secret: vault folder paths, accent colour, lock options.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct LockSettings {
    /// Lock after this many minutes with no input and nothing playing. 0 = never.
    pub idle_minutes: u32,
    /// Lock when Windows locks or the PC goes to sleep.
    pub on_system_lock: bool,
    /// Lock when the window is minimised.
    pub on_minimize: bool,
    /// Lock after this many minutes without mouse/keyboard input, even while
    /// something is playing. 0 = off.
    pub safety_net_minutes: u32,
    /// The combination that locks from anywhere (panickey.rs), like "Ctrl+Shift+L".
    pub panic_key: String,
    /// What counts as input for the two above: the keyboard and mouse in any
    /// program (true), or only in Media Vault's window.
    pub idle_whole_pc: bool,
}

impl Default for LockSettings {
    fn default() -> Self {
        Self {
            idle_minutes: 15,
            on_system_lock: true,
            on_minimize: false,
            safety_net_minutes: 0,
            panic_key: crate::panickey::USUAL.into(),
            idle_whole_pc: false,
        }
    }
}

/// One of your own looks in the 3D menu: the viewer's 3D settings (`depth…`) by their names in the config file.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct SavedLook {
    pub name: String,
    pub set: serde_json::Map<String, serde_json::Value>,
}

/// How pictures are scaled and how far the arrow keys jump in videos.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ViewerSettings {
    /// High-quality smoothing when a picture is shrunk to fit the window.
    pub smooth_fit: bool,
    /// Smoothing when zoomed in past 100%; off shows crisp square pixels.
    pub smooth_zoom: bool,
    /// Light sharpening after smoothing.
    pub sharpen: bool,
    /// ←/→ in videos jump this many seconds…
    pub seek_seconds: f64,
    /// …and Shift+←/→ this many.
    pub seek_big_seconds: f64,
    /// Sound: the last mute choice, used by every player (muted by default).
    pub muted: bool,
    /// Starts at 0 (a new key, so an older saved 80% doesn't carry over).
    pub sound_volume: f64,
    /// Items per row in the library grid (0 = automatic from the size slider).
    pub grid_columns: u32,
    /// A soft, blurred colour glow of the picture behind it instead of black.
    pub ambient: bool,
    /// Draw boxes around found faces in the viewer (also switched from the library).
    pub face_boxes: bool,
    /// Slideshow "Line up faces": the main face stays at the same place and size.
    pub align_faces: bool,
    /// The picture grows out of its grid tile when opened and shrinks back when closed.
    pub open_close_anim: bool,
    /// Slideshow: a small ring by the Slideshow button shows the time to the next item.
    pub slide_ring: bool,
    /// Face boxes in the viewer include the faces marked "not important" (dimmed).
    pub hidden_faces: bool,
    /// 3D photos: the picture follows the mouse (the 3D button in the viewer).
    pub depth_mouse: bool,
    /// 3D photos: how strong the depth is (1 = as designed; 0.3–3).
    pub depth_amount: f64,
    /// 3D photos with the mouse: how strongly it reacts (1 = the picture's edge leans all the way; 0.3–3).
    pub depth_react: f64,
    /// 3D photos (View ▾): still pictures move gently in depth, in slideshows and while just open.
    pub depth_auto: bool,
    /// 3D photos: how far the automatic movement goes (1 = as designed; 0.3–4).
    pub depth_motion: f64,
    /// 3D photos: how fast it moves (1 = as designed; 0.25–4).
    pub depth_speed: f64,
    /// 3D photos: the movement's shape ("random", "circle", "infinity", "side", "updown", "diagonal", "zoom", "drift", "spiral", "pendulum").
    pub depth_shape: String,
    /// 3D photos: how much depth-map edges are softened (0.25 sharp – 2 soft; 0 = automatic: Best 0.5, Fast 1).
    pub depth_edges: f64,
    /// The viewer's slideshow / timing settings last used (the window checks them when it reads them back).
    pub last_playback: Option<serde_json::Value>,
    /// 3D for moving pictures (GIFs, animated WebP/PNG, videos): its own switch and amount (0.2–3).
    pub depth_moving: bool,
    pub depth_moving_amount: f64,
    /// 3D to the beat: on, "push" or "bounce", strength (0.2–3).
    pub depth_beat: bool,
    pub depth_beat_kind: String,
    pub depth_beat_amount: f64,
    /// Prepared 3D for videos and GIFs: what the Prepare 3D window was last set to (each video keeps
    /// its own choices with its 3D). The long side of its pictures (512, 768 or 1024), every frame (1)
    /// or every second frame (2), a calmer 3D camera on them.
    pub video3d_size: u32,
    pub video3d_every: u32,
    pub video3d_calm: bool,
    /// The effects ticked: Lift-off (and its amount 0.3–3), 3D only on the subject, sharper depth
    /// edges (and their strength 0.2–1), Layered 3D with its fill on every 1st–3rd frame.
    pub video3d_lift: bool,
    pub video3d_lift_amount: f64,
    pub video3d_subject_only: bool,
    pub video3d_edges: bool,
    pub video3d_edges_amount: f64,
    pub video3d_layered: bool,
    /// The models ("" = the same as for pictures; fill "simple" = Simple).
    pub video3d_fill_every: u32,
    pub video3d_depth_model: String,
    pub video3d_subject_model: String,
    pub video3d_fill_model: String,
    /// The old slideshow setting "3D photos" has been carried over to depth_auto (done once).
    pub depth_auto_migrated: bool,
    /// 3D photos: which depth model ("v2-small", "da3-mono-large"; "" = the best one installed; the retired "da3-base" falls back to it).
    pub depth_model: String,
    /// 3D photos: "standard" or "high" (more detail, about twice as slow; models of any size only).
    pub depth_detail: String,
    /// Subject outlines: which model ("birefnet-lite", "birefnet"; "" = the best one installed).
    pub subject_model: String,
    /// 3D photos: what fills in behind a subject that moves ("migan", "lama"; "" = Simple: no model,
    /// the window's own fill).
    pub inpaint_model: String,
    /// 3D photos: the subject (from its outline) is lifted off the background, and how much (0.3–3).
    pub depth_lift: bool,
    pub depth_lift_amount: f64,
    /// Sharper depth edges (depth follows the subject outline) and how strongly (0.2–1).
    pub depth_edges3d: bool,
    /// Crisp edges (the depth model's own edges, put on the picture's, and filled in behind), Sharper fill,
    /// Auto strength (each picture moves as much as it can take), Smart camera (and in a way that suits it).
    pub depth_crisp: bool,
    pub depth_fill_sharp: bool,
    pub depth_auto_amount: bool,
    pub depth_smart: bool,
    /// Real 3D (SHARP), an experiment.
    pub depth_sharp: bool,
    pub depth_edges_strength: f64,
    /// The 3D menu's switch: off for now, with everything kept as it is set.
    pub depth_off: bool,
    /// The look last picked in the 3D menu, and your own looks (a name and the 3D settings it stands for).
    pub depth_look: String,
    pub depth_looks: Vec<SavedLook>,
    /// 3D only on the subject (the background stays still).
    pub depth_subject_only: bool,
    /// Layered 3D (the subject and a filled-in background as separate layers).
    pub depth_layered: bool,
    /// Work out depth maps and outlines of pictures while the computer is idle.
    pub depth_idle_prepare: bool,
    /// 3D looks for pictures (docs/picture-3d-looks-plan.md). Focus: what stays sharp ("subject",
    /// "mouse", "face"), the focus pull ("off", "start", "swing") and its time (0.5–3 s), the blur
    /// (0–1), the sharp range (0–1), round lights, miniature.
    pub depth_focus: bool,
    pub depth_focus_on: String,
    pub depth_focus_pull: String,
    pub depth_focus_pull_sec: f64,
    pub depth_focus_blur: f64,
    pub depth_focus_range: f64,
    pub depth_focus_round: bool,
    pub depth_focus_mini: bool,
    /// Border fill: its size (share of the short side, 0.04–0.15), spent on "zoom" (less) or "moves" (bigger).
    pub depth_border: bool,
    pub depth_border_size: f64,
    pub depth_border_use: String,
    // (Depth light and More layers were removed 2026-11-27: their old keys in config files are ignored.)
    /// Wiggle: 2–4 views, 3–8 per second, "bounce" or "round", "side" / "updown" / "diagonal",
    /// a short glide, the saved GIF's width (480, 640, 800).
    pub depth_wiggle: bool,
    pub depth_wiggle_views: u32,
    pub depth_wiggle_speed: f64,
    pub depth_wiggle_order: String,
    pub depth_wiggle_dir: String,
    pub depth_wiggle_smooth: bool,
    pub depth_wiggle_gif_width: u32,
    /// Discovery river: the current's speed (0.1–8, 1 = normal).
    pub river_flow: f64,
    /// Discovery river: how many items flow (0.4–2.5, 1 = as designed).
    pub river_density: f64,
    /// Discovery river: how many depth layers (2–8).
    pub river_layers: u32,
    /// Discovery river: "left" (flows in from the left) or "top" (falls from the top).
    pub river_dir: String,
    /// Face boxes in the viewer include the "poor faces" (too small, blurry or turned; dimmed).
    pub poor_faces: bool,
    /// Discovery river: "pictures" or "faces" (round bubbles of known people).
    pub river_mode: String,
    /// Discovery river: "both", only "pictures" (GIFs too) or only "videos".
    pub river_kinds: String,
    /// Faces river: whose faces (person folder ids; empty = everyone).
    pub river_people: Vec<i64>,
    /// Faces river: leave out faces smaller than this (px tall in the original picture; 0 = all).
    pub river_face_min: u32,
    // ---- a person's faces (face wall, Best faces, face time-lapse) ----
    /// "Smallest face" of the face wall, Best faces and the time-lapse
    /// (pixels tall in the original picture).
    pub face_wall_min: u32,
    pub best_faces_min: u32,
    pub timelapse_min: u32,
    /// Best faces: how many to show.
    pub best_faces_count: u32,
    /// Face time-lapse: faces per second (1–30).
    pub timelapse_fps: f64,
    /// Face time-lapse: morph into the next face instead of a cut.
    pub timelapse_morph: bool,
    /// Face time-lapse: the part of each face's time spent morphing (0.1–0.9).
    pub timelapse_morph_share: f64,
    /// Viewer: drag sideways beside the picture, or click at the far left / right, to go to the previous / next item.
    pub swipe_nav: bool,
}

impl Default for ViewerSettings {
    fn default() -> Self {
        Self {
            smooth_fit: true,
            smooth_zoom: true,
            sharpen: false,
            seek_seconds: 5.0,
            seek_big_seconds: 30.0,
            muted: true,
            sound_volume: 0.0,
            grid_columns: 0,
            ambient: false,
            face_boxes: false,
            align_faces: false,
            open_close_anim: true,
            slide_ring: true,
            hidden_faces: false,
            depth_mouse: false,
            depth_amount: 1.0,
            depth_react: 1.0,
            depth_auto: false,
            depth_motion: 1.0,
            depth_speed: 1.0,
            depth_shape: "random".into(),
            depth_edges: 0.0,
            last_playback: None,
            depth_moving: false,
            depth_moving_amount: 0.6,
            depth_beat: false,
            depth_beat_kind: "push".into(),
            depth_beat_amount: 1.0,
            video3d_size: 768,
            video3d_every: 1,
            video3d_calm: true,
            video3d_lift: false,
            video3d_lift_amount: 1.0,
            video3d_subject_only: false,
            video3d_edges: false,
            video3d_edges_amount: 0.7,
            video3d_layered: false,
            video3d_fill_every: 1,
            video3d_depth_model: String::new(),
            video3d_subject_model: String::new(),
            video3d_fill_model: String::new(),
            depth_auto_migrated: false,
            depth_model: String::new(),
            depth_detail: "standard".into(),
            subject_model: String::new(),
            inpaint_model: String::new(),
            depth_lift: false,
            depth_lift_amount: 1.0,
            depth_edges3d: false,
            depth_crisp: false,
            depth_fill_sharp: false,
            depth_auto_amount: false,
            depth_smart: false,
            depth_sharp: false,
            depth_edges_strength: 0.7,
            depth_off: false,
            depth_look: String::new(),
            depth_looks: Vec::new(),
            depth_subject_only: false,
            depth_layered: false,
            depth_idle_prepare: true,
            depth_focus: false,
            depth_focus_on: "subject".into(),
            depth_focus_pull: "off".into(),
            depth_focus_pull_sec: 1.5,
            depth_focus_blur: 0.4,
            depth_focus_range: 0.3,
            depth_focus_round: false,
            depth_focus_mini: false,
            depth_border: false,
            depth_border_size: 0.08,
            depth_border_use: "zoom".into(),
            depth_wiggle: false,
            depth_wiggle_views: 3,
            depth_wiggle_speed: 5.0,
            depth_wiggle_order: "bounce".into(),
            depth_wiggle_dir: "side".into(),
            depth_wiggle_smooth: false,
            depth_wiggle_gif_width: 640,
            river_flow: 1.0,
            river_density: 1.0,
            river_layers: 5,
            river_dir: "left".into(),
            poor_faces: false,
            river_mode: "pictures".into(),
            river_kinds: "both".into(),
            river_people: Vec::new(),
            river_face_min: 0,
            face_wall_min: 40,
            best_faces_min: 80,
            timelapse_min: 120,
            best_faces_count: 24,
            timelapse_fps: 8.0,
            timelapse_morph: false,
            timelapse_morph_share: 0.5,
            swipe_nav: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
#[derive(Default)]
pub struct KnownVault {
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct AppConfig {
    pub accent: String,
    pub lock: LockSettings,
    /// In clean full screen, show controls while the mouse moves.
    pub fullscreen_controls_on_mouse: bool,
    /// Grid previews of videos and GIFs: "all" (everything on screen plays,
    /// muted), "hover" (the one under the mouse plays, muted) or "off".
    pub preview: String,
    /// While previewing, the hovered video/GIF shows uncropped.
    pub whole_on_hover: bool,
    /// What plays in the grid: "auto" (the small preview clips, and the video itself
    /// under the mouse) or "tiny" (the clips, also under the mouse).
    pub preview_quality: String,
    /// Grid shows every item at its true shape (no cropping).
    pub grid_shape: bool,
    pub viewer: ViewerSettings,
    /// Use the web engine shipped next to the app (when there is one).
    pub builtin_engine: bool,
    /// The web engine keeps nothing on the disk (an InPrivate window, engine.rs). From the next start on.
    pub engine_private: bool,
    /// Small things the window remembers (switches.ts): only those in REMEMBERED.
    pub remembered: BTreeMap<String, String>,
    /// Make small preview clips of videos and GIFs in the background (smooth grids).
    pub make_previews: bool,
    /// `make_previews` was switched on once for everybody (App.tsx, December 2026): up to then "Stop" in
    /// the jobs ring switched it off for good. False in files from before; what you choose after that stays.
    pub previews_on_again: bool,
    /// Hide the app's windows from screenshots, screen recording and screen
    /// sharing (on Windows they show up black).
    pub block_capture: bool,
    /// How the library looks: sidebar, tiles, interface size, top bar.
    pub look: LookSettings,
    /// Remove camera info, location and dates from files that leave the
    /// vault (export, encrypted .7z, drag-out / copy to Explorer). Off by default.
    pub strip_metadata: bool,
    /// Files added on the PC that the window can't show (MOV, MKV, HEIC…) get a
    /// viewable MP4 / JPG copy after the import (viewable.rs). On by default.
    pub viewable_copies: bool,
    /// A Windows notification when a long job finishes while the window
    /// isn't in front (counts only, never names).
    pub notify_done: bool,
    pub vaults: Vec<KnownVault>,
    pub last_vault: Option<String>,
    /// Settings → Faces → "Poor faces": when a face is too small, blurry or turned to be trusted.
    pub poor_faces: PoorFaceSettings,
    /// After deleting for good (or the trash emptying itself), the space the
    /// deleted files leave inside the pack files is reclaimed in the
    /// background, so nothing of them is left in the vault folder.
    pub auto_reclaim: bool,
    /// Settings → "Remove deleted files' bytes right away": the automatic
    /// reclaim rewrites every pack holding anything deleted (off: only packs at
    /// least a quarter unused, `storage::AUTO_MIN_WASTE`). Works on its own, also with `auto_reclaim` off.
    pub reclaim_all: bool,
    /// While nobody is at the PC the vault is read through for damage, a few GB at a time (away.rs).
    pub self_check: bool,
    /// Today's pick: one picture shown after unlocking, once a day.
    pub todays_pick: bool,
    /// The face scan is paused (remembered across restarts).
    pub faces_paused: bool,
    /// New pictures are scanned for faces only while nobody is at the
    /// computer (no key or mouse for two minutes). Scans you ask for start at once.
    pub faces_away: bool,
}

// ---- poor faces settings (begin) ----
/// A face below these is a "poor face": never named on its own and never
/// learned from (unless you name it). Judged when asked, so changing these
/// re-sorts faces at once without scanning again.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct PoorFaceSettings {
    /// Faces shorter than this (pixels of the item itself) are poor. 0 = off.
    pub min_px: f64,
    /// Faces less sharp than this (a friendly 0–100 scale, see poorfaces.rs) are poor. 0 = off.
    pub blur: f64,
    /// Faces turned further away than this (degrees) are poor. 90 = off.
    pub turn: f64,
}

impl Default for PoorFaceSettings {
    fn default() -> Self {
        Self { min_px: 40.0, blur: 25.0, turn: 60.0 }
    }
}

impl PoorFaceSettings {
    /// Anything out of range (or not a number) is brought back in.
    pub fn sanitized(self) -> Self {
        let d = Self::default();
        let c = |x: f64, lo: f64, hi: f64, def: f64| if x.is_finite() { x.clamp(lo, hi) } else { def };
        Self { min_px: c(self.min_px, 0.0, 400.0, d.min_px), blur: c(self.blur, 0.0, 95.0, d.blur), turn: c(self.turn, 15.0, 90.0, d.turn) }
    }
}
// ---- poor faces settings (end) ----

pub const DEFAULT_ACCENT: &str = "#2ec4b6";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct LookSettings {
    /// The sidebar shows only icons and folder pictures.
    pub sidebar_rail: bool,
    /// The folder panel's width when not compact (px, 180–560; dragged on its right edge).
    pub sidebar_width: u32,
    /// Name, size and length show on the hovered tile.
    pub hover_info: bool,
    /// Square tiles are cropped around faces.
    pub face_crop: bool,
    /// Interface size (1 = normal).
    pub ui_scale: f64,
    /// "default", "oled", "graphite" or "midnight".
    pub style: String,
    /// Space between tiles (px) and corner roundness (px).
    pub tile_gap: u32,
    pub tile_radius: u32,
    /// Top-bar buttons in your order; hidden ones are left out. Empty = the default bar.
    pub top_bar: Vec<String>,
    /// The scroll preview strip beside the grid's scrollbar (long grids only).
    pub minimap: bool,
    /// Stacked folder cards fan out to the sides on hover (off: the front card just cycles).
    pub fan_cards: bool,
}

impl Default for LookSettings {
    fn default() -> Self {
        Self {
            sidebar_rail: false,
            sidebar_width: 260,
            hover_info: true,
            face_crop: false,
            ui_scale: 1.0,
            style: "default".into(),
            tile_gap: 10,
            tile_radius: 8,
            top_bar: Vec::new(),
            minimap: true,
            fan_cards: false,
        }
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            accent: DEFAULT_ACCENT.into(),
            lock: LockSettings::default(),
            fullscreen_controls_on_mouse: true,
            preview: "hover".into(),
            whole_on_hover: false,
            preview_quality: "auto".into(),
            grid_shape: false,
            viewer: ViewerSettings::default(),
            builtin_engine: true,
            engine_private: false,
            remembered: BTreeMap::new(),
            make_previews: true,
            previews_on_again: false,
            block_capture: true,
            look: LookSettings::default(),
            strip_metadata: false,
            viewable_copies: true,
            notify_done: true,
            vaults: Vec::new(),
            last_vault: None,
            poor_faces: PoorFaceSettings::default(),
            auto_reclaim: true,
            reclaim_all: false,
            self_check: true,
            todays_pick: true,
            faces_paused: false,
            faces_away: false,
        }
    }
}

impl AppConfig {
    /// Fix anything out of range instead of refusing to start.
    pub fn sanitized(mut self) -> Self {
        if !is_hex_color(&self.accent) {
            self.accent = DEFAULT_ACCENT.into();
        }
        self.accent = self.accent.to_ascii_lowercase();
        if !["all", "hover", "off"].contains(&self.preview.as_str()) {
            self.preview = "hover".into();
        }
        if !["auto", "tiny"].contains(&self.preview_quality.as_str()) {
            self.preview_quality = "auto".into();
        }
        let l = &mut self.look;
        l.ui_scale = if l.ui_scale.is_finite() { (l.ui_scale * 20.0).round().clamp(10.0, 40.0) / 20.0 } else { 1.0 };
        if !["default", "oled", "graphite", "midnight"].contains(&l.style.as_str()) {
            l.style = "default".into();
        }
        l.tile_gap = l.tile_gap.min(40);
        l.sidebar_width = if l.sidebar_width == 0 { 260 } else { l.sidebar_width.clamp(180, 560) };
        l.tile_radius = l.tile_radius.min(24);
        l.top_bar.truncate(40);
        let v = &mut self.viewer;
        let clamp =
            |x: f64, lo: f64, hi: f64, d: f64| if x.is_finite() { x.clamp(lo, hi) } else { d };
        v.seek_seconds = clamp(v.seek_seconds, 1.0, 600.0, 5.0);
        v.seek_big_seconds = clamp(v.seek_big_seconds, 1.0, 3600.0, 30.0);
        v.sound_volume = clamp(v.sound_volume, 0.0, 1.0, 0.0);
        v.grid_columns = v.grid_columns.min(16);
        self.poor_faces = self.poor_faces.clone().sanitized();
        if v.river_mode != "faces" {
            v.river_mode = "pictures".into();
        }
        if !matches!(v.river_kinds.as_str(), "pictures" | "videos") {
            v.river_kinds = "both".into();
        }
        if v.river_dir != "top" {
            v.river_dir = "left".into();
        }
        v.river_people.truncate(500);
        // A model id is a short name of a-z, 0-9 and "-" (anything else: the best one installed).
        let id_ok = v.depth_model.len() <= 40 && v.depth_model.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if !id_ok {
            v.depth_model.clear();
        }
        let id_ok = v.subject_model.len() <= 40 && v.subject_model.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if !id_ok {
            v.subject_model.clear();
        }
        let id_ok = v.inpaint_model.len() <= 40 && v.inpaint_model.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if !id_ok {
            v.inpaint_model.clear();
        }
        v.depth_lift_amount = clamp(v.depth_lift_amount, 0.3, 3.0, 1.0);
        v.depth_edges_strength = clamp(v.depth_edges_strength, 0.2, 1.0, 0.7);
        // Your own looks: a short name each, only plain 3D settings in them, and not more than the menu can show.
        v.depth_look = v.depth_look.chars().take(60).collect();
        for l in &mut v.depth_looks {
            l.name = l.name.trim().chars().take(24).collect();
            l.set.retain(|k, x| {
                k.starts_with("depth") && k.len() < 40 && (x.is_boolean() || x.is_number() || x.as_str().is_some_and(|s| s.len() < 40))
            });
            while l.set.len() > 60 {
                let Some(k) = l.set.keys().next_back().cloned() else { break };
                l.set.remove(&k);
            }
        }
        v.depth_looks.retain(|l| !l.name.is_empty());
        v.depth_looks.truncate(12);
        // 3D looks: anything unknown or out of range goes back to its default.
        fn pick(x: &mut String, ok: &[&str], d: &str) {
            if !ok.contains(&x.as_str()) {
                *x = d.into();
            }
        }
        pick(&mut v.depth_focus_on, &["subject", "mouse", "face"], "subject");
        pick(&mut v.depth_focus_pull, &["off", "start", "swing"], "off");
        v.depth_focus_pull_sec = clamp(v.depth_focus_pull_sec, 0.5, 3.0, 1.5);
        v.depth_focus_blur = clamp(v.depth_focus_blur, 0.0, 1.0, 0.4);
        v.depth_focus_range = clamp(v.depth_focus_range, 0.0, 1.0, 0.3);
        v.depth_border_size = clamp(v.depth_border_size, 0.04, 0.15, 0.08);
        pick(&mut v.depth_border_use, &["zoom", "moves"], "zoom");
        v.depth_wiggle_views = v.depth_wiggle_views.clamp(2, 4);
        v.depth_wiggle_speed = clamp(v.depth_wiggle_speed, 3.0, 8.0, 5.0);
        pick(&mut v.depth_wiggle_order, &["bounce", "round"], "bounce");
        pick(&mut v.depth_wiggle_dir, &["side", "updown", "diagonal"], "side");
        if ![480, 640, 800].contains(&v.depth_wiggle_gif_width) {
            v.depth_wiggle_gif_width = 640;
        }
        v.depth_edges = if v.depth_edges.is_finite() && v.depth_edges > 0.0 { v.depth_edges.clamp(0.25, 2.0) } else { 0.0 };
        // Only a small object is kept (anything else is dropped).
        if v.last_playback.as_ref().is_some_and(|p| !p.is_object() || p.to_string().len() > 20_000) {
            v.last_playback = None;
        }
        v.depth_moving_amount = clamp(v.depth_moving_amount, 0.2, 3.0, 0.6);
        if ![512, 768, 1024].contains(&v.video3d_size) {
            v.video3d_size = 768;
        }
        if v.video3d_every != 2 {
            v.video3d_every = 1;
        }
        v.video3d_lift_amount = clamp(v.video3d_lift_amount, 0.3, 3.0, 1.0);
        v.video3d_edges_amount = clamp(v.video3d_edges_amount, 0.2, 1.0, 0.7);
        v.video3d_fill_every = v.video3d_fill_every.clamp(1, 3);
        for id in [&mut v.video3d_depth_model, &mut v.video3d_subject_model, &mut v.video3d_fill_model] {
            if id.len() > 40 || !id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
                id.clear();
            }
        }
        v.depth_beat_amount = clamp(v.depth_beat_amount, 0.2, 3.0, 1.0);
        if v.depth_beat_kind != "bounce" {
            v.depth_beat_kind = "push".into();
        }
        if v.depth_detail != "high" {
            v.depth_detail = "standard".into();
        }
        v.river_face_min = v.river_face_min.min(5000);
        self.lock.idle_minutes = self.lock.idle_minutes.min(24 * 60);
        self.lock.safety_net_minutes = self.lock.safety_net_minutes.min(24 * 60);
        self.remembered.retain(|k, v| may_remember(k, v));
        if !crate::panickey::valid(&self.lock.panic_key) {
            self.lock.panic_key = crate::panickey::USUAL.into();
        }
        let mut seen = std::collections::HashSet::new();
        self.vaults
            .retain(|v| !v.path.trim().is_empty() && seen.insert(v.path.to_lowercase()));
        self
    }

    pub fn add_vault(&mut self, path: &str) {
        if !self
            .vaults
            .iter()
            .any(|v| v.path.eq_ignore_ascii_case(path))
        {
            self.vaults.push(KnownVault {
                path: path.to_string(),
            });
        }
    }

    pub fn forget_vault(&mut self, path: &str) {
        self.vaults.retain(|v| !v.path.eq_ignore_ascii_case(path));
        if self
            .last_vault
            .as_deref()
            .is_some_and(|p| p.eq_ignore_ascii_case(path))
        {
            self.last_vault = None;
        }
    }
}

pub fn is_hex_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

/// What the window may remember in the settings file, which isn't encrypted:
/// how it was left, never anything about a vault (switches.ts has the same list).
const REMEMBERED: &[&str] = &[
    "mv-3d-starts",
    "viewerInfoOpen",
    "mv.mini",
    "mv-museum-quality",
    "mv.phoneTransferNoteSeen",
    "mv-f-is-favourite",
    "mv-prep-inuse",
    "mv-prep-outlines",
    "mv-half-size-seen",
    "mv-audio-volume",
    "mv-panic-key-told",
    "multiscreen.applyToAll",
    "mv-upscale-model",
    "mv-3d-speeds",
    "mv-settings-page",
];

pub fn may_remember(key: &str, value: &str) -> bool {
    REMEMBERED.contains(&key) && value.len() <= 16 * 1024
}

/// Where config.json lives.
pub fn config_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let portable = dir.join("data");
        if fs::create_dir_all(&portable).is_ok() && is_writable(&portable) {
            return portable;
        }
    }
    let base = std::env::var_os("APPDATA")
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("MediaVault");
    let _ = fs::create_dir_all(&dir);
    dir
}

fn is_writable(dir: &Path) -> bool {
    let probe = dir.join(".write-test");
    let ok = fs::write(&probe, b"x").is_ok();
    let _ = fs::remove_file(probe);
    ok
}

pub fn load(dir: &Path) -> AppConfig {
    let main = dir.join("config.json");
    let bak = dir.join("config.json.bak");
    for p in [&main, &bak] {
        if let Ok(bytes) = fs::read(p)
            && let Ok(cfg) = serde_json::from_slice::<AppConfig>(&bytes)
        {
            return cfg.sanitized();
        }
    }
    AppConfig::default()
}

pub fn save(dir: &Path, cfg: &AppConfig) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let json = serde_json::to_vec_pretty(cfg).map_err(std::io::Error::other)?;
    for name in ["config.json", "config.json.bak"] {
        let path = dir.join(name);
        let tmp = dir.join(format!("{name}.tmp"));
        let mut f = fs::File::create(&tmp)?;
        f.write_all(&json)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, &path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn river_faces_settings_are_kept_sane() {
        let c: AppConfig = serde_json::from_str::<AppConfig>(r#"{"viewer":{"riverMode":"faces","riverPeople":[3,9],"riverFaceMin":120}}"#).unwrap().sanitized();
        assert_eq!((c.viewer.river_mode.as_str(), c.viewer.river_people.clone(), c.viewer.river_face_min), ("faces", vec![3, 9], 120));
        let c: AppConfig = serde_json::from_str::<AppConfig>(r#"{"viewer":{"riverMode":"other","riverFaceMin":99999}}"#).unwrap().sanitized();
        assert_eq!((c.viewer.river_mode.as_str(), c.viewer.river_face_min), ("pictures", 5000));
        assert_eq!(c.viewer.river_dir, "left");
        assert_eq!(c.viewer.river_kinds, "both");
        for (kinds, want) in [("videos", "videos"), ("pictures", "pictures"), ("music", "both")] {
            let c: AppConfig = serde_json::from_str::<AppConfig>(&format!(r#"{{"viewer":{{"riverKinds":"{kinds}"}}}}"#)).unwrap().sanitized();
            assert_eq!(c.viewer.river_kinds, want);
        }
        let c: AppConfig = serde_json::from_str::<AppConfig>(r#"{"viewer":{"riverDir":"top"}}"#).unwrap().sanitized();
        assert_eq!(c.viewer.river_dir, "top");
    }

    #[test]
    fn folder_panel_width_reads_old_files_and_is_kept_in_range() {
        let c: AppConfig = serde_json::from_str::<AppConfig>(r#"{"look":{"sidebarRail":true}}"#).unwrap().sanitized();
        assert_eq!((c.look.sidebar_width, c.look.sidebar_rail), (260, true));
        let c: AppConfig = serde_json::from_str::<AppConfig>(r#"{"look":{"sidebarWidth":333}}"#).unwrap().sanitized();
        assert_eq!(c.look.sidebar_width, 333);
        let back: AppConfig = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back.look.sidebar_width, 333);
        for (w, want) in [(0, 260), (12, 180), (9000, 560)] {
            let mut c = AppConfig::default();
            c.look.sidebar_width = w;
            assert_eq!(c.sanitized().look.sidebar_width, want, "{w}");
        }
    }

    #[test]
    fn the_panic_key_reads_old_files_and_refuses_nonsense() {
        for (json, want) in [
            (r#"{"lock":{"idleMinutes":3}}"#, "Ctrl+Shift+L"),
            (r#"{"lock":{"panicKey":"Ctrl+F9"}}"#, "Ctrl+F9"),
            (r#"{"lock":{"panicKey":"Ctrl+C"}}"#, "Ctrl+Shift+L"),
        ] {
            assert_eq!(serde_json::from_str::<AppConfig>(json).unwrap().sanitized().lock.panic_key, want);
        }
    }

    #[test]
    fn the_window_remembers_only_what_is_on_the_list() {
        let c: AppConfig = serde_json::from_str::<AppConfig>(r#"{"remembered":{"mv.mini":"x","mv.todaysPick.D:/Vault":"1"}}"#).unwrap().sanitized();
        assert_eq!(c.remembered.into_iter().collect::<Vec<_>>(), [("mv.mini".to_string(), "x".to_string())]);
        assert!(!may_remember("mv.mini", &"x".repeat(20_000)));
        let old = AppConfig::default();
        assert!(!old.engine_private && old.remembered.is_empty());
    }

    #[test]
    fn defaults_are_teal_and_idle_15() {
        let c = AppConfig::default();
        assert_eq!(c.accent, "#2ec4b6");
        assert_eq!(c.lock.idle_minutes, 15);
        assert!(c.lock.on_system_lock);
        assert!(!c.lock.on_minimize);
        assert_eq!(c.lock.safety_net_minutes, 0);
        assert!(!c.lock.idle_whole_pc, "only this app's window counts, as before");
        assert!(c.fullscreen_controls_on_mouse);
        assert!(c.block_capture);
    }

    #[test]
    fn video_3d_window_choices_are_kept_and_checked() {
        // An older file (with the retired "video3dParts") reads with nothing ticked.
        let c: AppConfig = serde_json::from_str::<AppConfig>(r#"{"viewer":{"video3dParts":"all"}}"#).unwrap().sanitized();
        assert!(!c.viewer.video3d_lift && !c.viewer.video3d_layered && !c.viewer.video3d_edges && !c.viewer.video3d_subject_only);
        assert_eq!(c.viewer.video3d_lift_amount, 1.0);
        let c: AppConfig = serde_json::from_str::<AppConfig>(
            r#"{"viewer":{"video3dLift":true,"video3dLiftAmount":9,"video3dEdges":true,"video3dEdgesAmount":0.01,"video3dLayered":true}}"#,
        )
        .unwrap()
        .sanitized();
        assert!(c.viewer.video3d_lift && c.viewer.video3d_edges && c.viewer.video3d_layered);
        assert_eq!(c.viewer.video3d_lift_amount, 3.0);
        assert_eq!(c.viewer.video3d_edges_amount, 0.2);
    }

    #[test]
    fn privacy_and_notify_defaults_for_older_config_files() {
        let c: AppConfig = serde_json::from_str(r##"{"accent":"#2ec4b6"}"##).unwrap();
        assert!(!c.strip_metadata, "metadata removal is opt-in");
        assert!(c.notify_done && c.viewable_copies);
        let c: AppConfig = serde_json::from_str::<AppConfig>(r#"{"stripMetadata":true,"notifyDone":false,"viewableCopies":false}"#).unwrap().sanitized();
        assert!(c.strip_metadata && !c.notify_done && !c.viewable_copies);
        // A broken value doesn't stop the app: the file falls back to defaults.
        let t = tempfile::tempdir().unwrap();
        fs::write(t.path().join("config.json"), br#"{"stripMetadata":"yes"}"#).unwrap();
        assert!(!load(t.path()).strip_metadata);
    }

    #[test]
    fn block_capture_is_on_for_older_config_files() {
        let c: AppConfig = serde_json::from_str(r##"{"accent":"#2ec4b6"}"##).unwrap();
        assert!(c.block_capture);
        let c: AppConfig = serde_json::from_str(r#"{"blockCapture":false}"#).unwrap();
        assert!(!c.block_capture);
    }

    #[test]
    fn save_load_round_trip_and_corrupt_file_falls_back() {
        let t = tempfile::tempdir().unwrap();
        let mut c = AppConfig {
            accent: "#A78BFA".into(),
            ..Default::default()
        };
        c.add_vault("D:\\Vaults\\Photos");
        c.add_vault("d:\\vaults\\photos"); // same path, different case
        save(t.path(), &c.clone().sanitized()).unwrap();
        let l = load(t.path());
        assert_eq!(l.accent, "#a78bfa");
        assert_eq!(l.vaults.len(), 1);

        fs::write(t.path().join("config.json"), b"{ broken").unwrap();
        assert_eq!(load(t.path()).accent, "#a78bfa"); // from .bak

        fs::write(t.path().join("config.json.bak"), b"also broken").unwrap();
        assert_eq!(load(t.path()), AppConfig::default());
    }

    #[test]
    fn unknown_or_missing_fields_are_tolerated() {
        let c: AppConfig =
            serde_json::from_str(r#"{"accent":"nope","futureSetting":1,"lock":{"idleMinutes":5}}"#)
                .unwrap();
        let c = c.sanitized();
        assert_eq!(c.accent, DEFAULT_ACCENT);
        assert_eq!(c.lock.idle_minutes, 5);
        assert!(c.lock.on_system_lock && !c.lock.idle_whole_pc);
    }

    #[test]
    fn config_files_from_before_smart_search_was_removed_still_load() {
        let c: AppConfig = serde_json::from_str(
            r#"{"smartSearch":true,"smartIndex":false,"smartEnabled":true,"makePreviews":false,"todaysPick":false}"#,
        )
        .unwrap();
        assert!(!c.make_previews && !c.todays_pick, "the other settings are kept");
        assert!(!c.previews_on_again, "the window switches preview clips on once");
        let saved = serde_json::to_string(&c).unwrap();
        assert!(!saved.contains("smart"), "and the smart-search ones are gone: {saved}");
    }

    #[test]
    fn depth_motion_settings_default_for_older_config_files_and_round_trip() {
        let v: ViewerSettings = serde_json::from_str(r#"{"depthAmount":2}"#).unwrap();
        assert!(!v.depth_auto && !v.depth_auto_migrated);
        assert_eq!((v.depth_motion, v.depth_speed, v.depth_shape.as_str()), (1.0, 1.0, "random"));
        let v: ViewerSettings = serde_json::from_str(
            r#"{"depthAuto":true,"depthMotion":3.5,"depthSpeed":0.25,"depthShape":"spiral","depthAutoMigrated":true}"#,
        )
        .unwrap();
        assert!(v.depth_auto && v.depth_auto_migrated);
        assert_eq!((v.depth_motion, v.depth_speed, v.depth_shape.as_str()), (3.5, 0.25, "spiral"));
        let back: ViewerSettings = serde_json::from_str(&serde_json::to_string(&v).unwrap()).unwrap();
        assert_eq!(back, v);
    }

    #[test]
    fn depth_model_settings_default_and_are_sanitised() {
        let v: ViewerSettings = serde_json::from_str(r#"{"depthAmount":2}"#).unwrap();
        assert_eq!((v.depth_model.as_str(), v.depth_detail.as_str()), ("", "standard"));
        let mut c = AppConfig::default();
        c.viewer.depth_model = "da3-base".into();
        c.viewer.depth_detail = "high".into();
        let c = c.sanitized();
        assert_eq!((c.viewer.depth_model.as_str(), c.viewer.depth_detail.as_str()), ("da3-base", "high"));
        let mut c = AppConfig::default();
        c.viewer.depth_model = "..\\evil".into();
        c.viewer.depth_detail = "ultra".into();
        let c = c.sanitized();
        assert_eq!((c.viewer.depth_model.as_str(), c.viewer.depth_detail.as_str()), ("", "standard"));
    }

    #[test]
    fn subject_settings_default_and_are_sanitised() {
        let v: ViewerSettings = serde_json::from_str(r#"{"depthAmount":2}"#).unwrap();
        assert_eq!(v.subject_model, "");
        assert_eq!((v.depth_lift, v.depth_lift_amount), (false, 1.0));
        let v: ViewerSettings = serde_json::from_str(
            r#"{"subjectModel":"birefnet","depthLift":true,"depthLiftAmount":2.5}"#,
        )
        .unwrap();
        assert_eq!((v.subject_model.as_str(), v.depth_lift, v.depth_lift_amount), ("birefnet", true, 2.5));
        let back: ViewerSettings = serde_json::from_str(&serde_json::to_string(&v).unwrap()).unwrap();
        assert_eq!(back, v);
        let mut c = AppConfig { viewer: v, ..AppConfig::default() };
        assert_eq!(c.clone().sanitized().viewer.subject_model, "birefnet");
        c.viewer.subject_model = "C:\\evil".into();
        c.viewer.depth_lift_amount = 9.0;
        let c = c.sanitized();
        assert_eq!((c.viewer.subject_model.as_str(), c.viewer.depth_lift_amount), ("", 3.0));
        let mut c = AppConfig::default();
        c.viewer.depth_lift_amount = 0.0;
        assert_eq!(c.sanitized().viewer.depth_lift_amount, 0.3);
    }

    #[test]
    fn your_own_3d_looks_are_kept_and_sanitised() {
        let v: ViewerSettings = serde_json::from_str(r#"{"depthAmount":2}"#).unwrap();
        assert!(!v.depth_off && v.depth_look.is_empty() && v.depth_looks.is_empty(), "nothing of it in older config files");
        let v: ViewerSettings = serde_json::from_str(
            r#"{"depthOff":true,"depthLook":"my:Evening","depthLooks":[{"name":" Evening ","set":{"depthShape":"orbit","depthAmount":1.5,"depthLift":true,"depthModel":{"a":1},"panicKey":"x"}},{"name":"  "}]}"#,
        )
        .unwrap();
        let back: ViewerSettings = serde_json::from_str(&serde_json::to_string(&v).unwrap()).unwrap();
        assert_eq!(back, v);
        let s = AppConfig { viewer: v, ..AppConfig::default() }.sanitized().viewer;
        assert!(s.depth_off);
        assert_eq!(s.depth_look, "my:Evening");
        assert_eq!(s.depth_looks.len(), 1, "one without a name is dropped");
        assert_eq!(s.depth_looks[0].name, "Evening");
        let mut kept: Vec<&str> = s.depth_looks[0].set.keys().map(String::as_str).collect();
        kept.sort_unstable();
        assert_eq!(kept, ["depthAmount", "depthLift", "depthShape"]);
        let mut c = AppConfig::default();
        c.viewer.depth_looks = vec![SavedLook { name: "x".repeat(99), ..SavedLook::default() }; 40];
        let s = c.sanitized().viewer;
        assert_eq!((s.depth_looks.len(), s.depth_looks[0].name.len()), (12, 24));
    }

    #[test]
    fn inpaint_model_setting_defaults_and_is_sanitised() {
        let v: ViewerSettings = serde_json::from_str(r#"{"depthAmount":2}"#).unwrap();
        assert_eq!(v.inpaint_model, "", "Simple (no model) by default");
        let v: ViewerSettings = serde_json::from_str(r#"{"inpaintModel":"lama"}"#).unwrap();
        assert_eq!(v.inpaint_model, "lama");
        let back: ViewerSettings = serde_json::from_str(&serde_json::to_string(&v).unwrap()).unwrap();
        assert_eq!(back, v);
        let mut c = AppConfig { viewer: v, ..AppConfig::default() };
        assert_eq!(c.clone().sanitized().viewer.inpaint_model, "lama");
        for bad in ["..\\evil", "MI-GAN", "a b", &"x".repeat(41)] {
            c.viewer.inpaint_model = bad.into();
            assert_eq!(c.clone().sanitized().viewer.inpaint_model, "", "{bad}");
        }
    }

    #[test]
    fn picture_3d_looks_default_round_trip_and_are_sanitised() {
        let v: ViewerSettings = serde_json::from_str(r#"{"depthAmount":2}"#).unwrap();
        assert!(!v.depth_focus && !v.depth_border && !v.depth_wiggle, "all off for older config files");
        assert!(!v.depth_crisp && !v.depth_fill_sharp && !v.depth_auto_amount && !v.depth_smart, "these too");
        let on: ViewerSettings = serde_json::from_str(r#"{"depthCrisp":true,"depthFillSharp":true,"depthAutoAmount":true,"depthSmart":true}"#).unwrap();
        assert!(on.depth_crisp && on.depth_fill_sharp && on.depth_auto_amount && on.depth_smart);
        assert_eq!((v.depth_focus_on.as_str(), v.depth_border_use.as_str()), ("subject", "zoom"));
        assert_eq!((v.depth_wiggle_views, v.depth_wiggle_gif_width), (3, 640));
        let v: ViewerSettings = serde_json::from_str(
            r#"{"depthFocus":true,"depthFocusOn":"mouse","depthFocusPull":"swing","depthLight":true,"depthLightFollow":"fixed","depthLightSide":"right","depthBorder":true,"depthBorderUse":"moves","depthMulti":true,"depthMultiMax":3,"depthWiggle":true,"depthWiggleViews":4,"depthWiggleOrder":"round"}"#,
        )
        .unwrap();
        let back: ViewerSettings = serde_json::from_str(&serde_json::to_string(&v).unwrap()).unwrap();
        assert_eq!(back, v);
        let s = AppConfig { viewer: v, ..AppConfig::default() }.sanitized().viewer;
        assert_eq!((s.depth_focus_on.as_str(), s.depth_focus_pull.as_str()), ("mouse", "swing"));
        assert_eq!((s.depth_border_use.as_str(), s.depth_wiggle_views, s.depth_wiggle_order.as_str()), ("moves", 4, "round"));
        let mut c = AppConfig::default();
        c.viewer.depth_focus_on = "nose".into();
        c.viewer.depth_focus_blur = 9.0;
        c.viewer.depth_border_size = f64::NAN;
        c.viewer.depth_wiggle_views = 0;
        c.viewer.depth_wiggle_speed = 50.0;
        c.viewer.depth_wiggle_gif_width = 333;
        let s = c.sanitized().viewer;
        assert_eq!((s.depth_focus_on.as_str(), s.depth_focus_blur, s.depth_border_size), ("subject", 1.0, 0.08));
        assert_eq!((s.depth_wiggle_views, s.depth_wiggle_speed, s.depth_wiggle_gif_width), (2, 8.0, 640));
    }

    #[test]
    fn forget_vault_clears_last_vault() {
        let mut c = AppConfig::default();
        c.add_vault("E:\\A");
        c.last_vault = Some("E:\\A".into());
        c.forget_vault("e:\\a");
        assert!(c.vaults.is_empty());
        assert!(c.last_vault.is_none());
    }
}
