//! Connects the window with the edits, the player and the export.
//!
//! Everything here runs on the window's thread. Other threads hand over their
//! results with `on_window`.

use std::{
    cell::RefCell,
    collections::HashMap,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command as Process,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, VecModel, Weak};

use crate::{
    ClipItem, ExportStep, MainWindow, PieceItem, SetupStep, Theme, UpdateStep,
    export::{self, ExportError, Plan, Profile, Progress},
    ffmpeg,
    player::{Command, Event, Player},
    project::{Edit, Media, Piece, Place, SECOND, Side, Us},
    reader::Image,
    report,
    settings::Settings,
    setup,
    update::{self, Update, UpdateError},
};

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<T>(action: impl FnOnce(&mut State) -> T) -> Option<T> {
    STATE.with_borrow_mut(|state| state.as_mut().map(action))
}

/// Runs something on the window's thread.
fn on_window(action: impl FnOnce(&mut State) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || {
        with(action);
    });
}

struct Clip {
    media: Arc<Media>,
    edit: Edit,
}

struct Job {
    cancel: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

/// The free limit since August 2026.
const DISCORD: Profile = Profile::Discord { megabytes: 20 };

struct State {
    window: Weak<MainWindow>,
    clips: Vec<Clip>,
    active: Option<usize>,
    clip_rows: Rc<VecModel<ClipItem>>,
    piece_rows: Rc<VecModel<PieceItem>>,
    thumbs: HashMap<PathBuf, slint::Image>,
    /// Images along each video of the timeline. Empty until they arrive.
    strips: HashMap<PathBuf, slint::Image>,
    strip_maker: Sender<Arc<Media>>,
    player: Player,
    /// Answers from before this turn belong to another clip.
    first_turn: u64,
    playing: bool,
    /// Playback goes on when the user lets go of the timeline.
    resume: bool,
    /// Delete acts on what was used last: the list or the timeline.
    list_was_last: bool,
    move_to: Option<usize>,
    settings: Settings,
    job: Option<Job>,
    exported: Option<PathBuf>,
    /// Videos that wait until FFmpeg is there to read them.
    waiting: Vec<(Vec<PathBuf>, bool)>,
    update: Option<Update>,
    /// Set to stop the download of the update.
    stop_update: Arc<AtomicBool>,
    opener: Sender<Request>,
    opening: usize,
    message_timer: Timer,
}

struct Request {
    path: PathBuf,
    join: bool,
}

pub fn start(window: &MainWindow, files: Vec<PathBuf>) {
    let clip_rows = Rc::new(VecModel::default());
    let piece_rows = Rc::new(VecModel::default());
    window.set_version(env!("CARGO_PKG_VERSION").into());
    window.set_clips(ModelRc::from(clip_rows.clone()));
    window.set_pieces(ModelRc::from(piece_rows.clone()));
    STATE.set(Some(State {
        window: window.as_weak(),
        clips: Vec::new(),
        active: None,
        clip_rows,
        piece_rows,
        thumbs: HashMap::new(),
        strips: HashMap::new(),
        strip_maker: start_strip_maker(),
        player: start_player(),
        first_turn: 0,
        playing: false,
        resume: false,
        list_was_last: false,
        move_to: None,
        settings: Settings::load(),
        job: None,
        exported: None,
        waiting: Vec::new(),
        update: None,
        stop_update: Arc::default(),
        opener: start_opener(),
        opening: 0,
        message_timer: Timer::default(),
    }));
    with(|state| {
        window.set_large(state.settings.large_preview);
        window.global::<Theme>().set_saved(state.settings.color);
        state.show_volume();
    });
    connect(window);
    if ffmpeg::is_ready() {
        export::prepare();
    } else {
        set_up();
    }
    add(files, false);
    thread::spawn(|| {
        update::clean_up();
        if let Some(update) = update::find() {
            on_window(move |state| {
                state
                    .window()
                    .set_update_version(update.version.as_str().into());
                state.update = Some(update);
            });
        }
    });
}

/// Downloads what moment.exe needs, when it came without it.
fn set_up() {
    with(|state| {
        state.window().set_setup_progress(0.0);
        state.window().set_setup_step(SetupStep::Running);
    });
    thread::spawn(|| {
        let result = setup::install(|done| {
            on_window(move |state| state.window().set_setup_progress(done));
        });
        let _ = slint::invoke_from_event_loop(move || {
            let waiting = with(|state| match result {
                Ok(()) => {
                    state.window().set_setup_step(SetupStep::Ready);
                    std::mem::take(&mut state.waiting)
                }
                Err(error) => {
                    report::note(&format!("setup failed: {error:?}"));
                    state.window().set_setup_step(SetupStep::Failed);
                    Vec::new()
                }
            });
            if ffmpeg::is_ready() {
                export::prepare();
            }
            for (files, join) in waiting.unwrap_or_default() {
                add(files, join);
            }
        });
    });
}

/// Stops an export that is still going, so it does not leave half a file.
pub fn finish() {
    let state = STATE.take();
    if let Some(job) = state.and_then(|state| state.job) {
        job.cancel.store(true, Ordering::Relaxed);
        let _ = job.thread.join();
    }
}

fn start_player() -> Player {
    let waiting: Arc<Mutex<Vec<(u64, Event)>>> = Arc::default();
    Player::new(move |turn, event| {
        let mut events = waiting.lock().unwrap();
        // The window only needs the newest image.
        if let (Some((_, Event::Frame { .. })), Event::Frame { .. }) = (events.last(), &event) {
            events.pop();
        }
        events.push((turn, event));
        if events.len() == 1 {
            let waiting = waiting.clone();
            on_window(move |state| {
                let events = std::mem::take(&mut *waiting.lock().unwrap());
                for (turn, event) in events {
                    state.on_player(turn, event);
                }
            });
        }
    })
}

/// Reads files in the order they were added, and their small images after.
fn start_opener() -> Sender<Request> {
    let (opener, requests) = mpsc::channel::<Request>();
    let (thumbs, pending) = mpsc::channel::<Arc<Media>>();
    thread::spawn(move || {
        for Request { path, join } in requests {
            let media = ffmpeg::probe(&path).map(Arc::new);
            if let Ok(media) = &media {
                let _ = thumbs.send(media.clone());
            }
            on_window(move |state| state.opened(&path, media, join));
        }
    });
    thread::spawn(move || {
        for media in pending {
            if let Some(pixels) = ffmpeg::thumbnail(&media) {
                let image =
                    Image::clone_from_slice(&pixels, ffmpeg::THUMB_WIDTH, ffmpeg::THUMB_HEIGHT);
                on_window(move |state| state.set_thumb(&media, image));
            }
        }
    });
    opener
}

fn start_strip_maker() -> Sender<Arc<Media>> {
    let (maker, requests) = mpsc::channel::<Arc<Media>>();
    thread::spawn(move || {
        for media in requests {
            if let Some(pixels) = ffmpeg::strip(&media) {
                let width = ffmpeg::STRIP_IMAGES * ffmpeg::STRIP_WIDTH;
                let image = Image::clone_from_slice(&pixels, width, ffmpeg::STRIP_HEIGHT);
                on_window(move |state| {
                    let image = slint::Image::from_rgba8(image);
                    state.strips.insert(media.path.clone(), image);
                    state.refresh();
                });
            }
        }
    });
    maker
}

/// Adds the videos among these paths. Folders bring the videos inside.
pub fn add(paths: Vec<PathBuf>, join: bool) {
    if !ffmpeg::is_ready() {
        with(|state| state.waiting.push((paths, join)));
        return;
    }
    let mut files = Vec::new();
    let mut ignored = false;
    for path in paths {
        if path.is_dir() {
            let mut inside: Vec<PathBuf> = std::fs::read_dir(&path)
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| ffmpeg::is_video(path))
                .collect();
            inside.sort();
            files.extend(inside);
        } else if ffmpeg::is_video(&path) {
            files.push(path);
        } else {
            ignored = true;
        }
    }
    with(|state| {
        if files.is_empty() && ignored {
            state.say("That is not a video");
        }
        for path in files {
            state.opening += 1;
            let _ = state.opener.send(Request { path, join });
        }
        state.window().set_loading(state.opening > 0);
    });
}

fn pick_videos(join: bool) {
    static OPEN: AtomicBool = AtomicBool::new(false);
    if OPEN.swap(true, Ordering::Relaxed) {
        return;
    }
    // Apart, so the window keeps working behind the dialog.
    thread::spawn(move || {
        let files = rfd::FileDialog::new()
            .add_filter("Videos", &ffmpeg::EXTENSIONS)
            .pick_files();
        OPEN.store(false, Ordering::Relaxed);
        if let Some(files) = files {
            let _ = slint::invoke_from_event_loop(move || add(files, join));
        }
    });
}

fn pick_folder(current: PathBuf) {
    static OPEN: AtomicBool = AtomicBool::new(false);
    if OPEN.swap(true, Ordering::Relaxed) {
        return;
    }
    thread::spawn(move || {
        let folder = rfd::FileDialog::new().set_directory(current).pick_folder();
        OPEN.store(false, Ordering::Relaxed);
        if let Some(folder) = folder {
            on_window(move |state| {
                // Choosing the video's own folder goes back to following it.
                let own = state.edit().and_then(|edit| own_folder(edit.pieces()));
                state.settings.folder = (own.as_ref() != Some(&folder)).then_some(folder);
                state.settings.save();
                state.show_export();
            });
        }
    });
}

fn connect(window: &MainWindow) {
    macro_rules! on {
        ($($signal:ident |$state:ident $(, $argument:ident)*| $action:expr;)*) => {
            $(window.$signal(move |$($argument),*| { with(|$state| $action); });)*
        };
    }
    window.on_add_videos(|| pick_videos(false));
    window.on_join_videos(|| pick_videos(true));
    window.on_setup_retry(set_up);
    window.on_export_choose_folder(|| {
        if let Some(Some(folder)) = with(|state| state.export_folder()) {
            pick_folder(folder);
        }
    });
    on! {
        on_open_clip |state, index| {
            state.list_was_last = true;
            state.open(index as usize);
        };
        on_remove_clip |state, index| state.remove(index as usize);
        on_join_clip |state, index| {
            if let Some(clip) = state.clips.get(index as usize) {
                let media = clip.media.clone();
                state.join(media);
            }
        };
        on_play_pause |state| state.play_pause();
        on_step |state, forward| state.step(forward);
        on_jump |state, seconds| {
            state.pause();
            let position = state.edit().map(|edit| edit.position);
            if let Some(position) = position {
                state.go_to(position + i64::from(seconds) * SECOND);
            }
        };
        on_trim_start |state| state.change(|edit| edit.trim(Side::Start));
        on_trim_end |state| state.change(|edit| edit.trim(Side::End));
        on_split |state| state.change(Edit::split);
        on_toggle_piece |state| state.change(|edit| edit.toggle(edit.selected));
        on_shift_piece |state, right| state.change(|edit| {
            let from = edit.selected;
            let to = if right { from + 1 } else { from.wrapping_sub(1) };
            edit.move_piece(from, to)
        });
        on_delete_pressed |state| {
            if state.list_was_last {
                if let Some(active) = state.active {
                    state.remove(active);
                }
            } else {
                state.change(|edit| edit.toggle(edit.selected));
            }
        };
        on_enlarge |state| {
            state.settings.large_preview = !state.settings.large_preview;
            state.settings.save();
            state.window().set_large(state.settings.large_preview);
        };
        on_volume_move |state, volume| {
            // At the bottom it is muted, and remembers the volume it had.
            state.settings.muted = volume <= 0.0;
            if volume > 0.0 {
                state.settings.volume = volume;
            }
            state.show_volume();
        };
        on_volume_released |state| state.settings.save();
        on_mute |state| {
            state.settings.muted = !state.settings.muted;
            // Coming back too low to hear would look broken.
            state.settings.volume = state.settings.volume.max(0.2);
            state.settings.save();
            state.show_volume();
        };
        on_choose_color |state, color| {
            state.settings.color = color;
            state.settings.save();
            state.window().global::<Theme>().set_saved(color);
        };
        on_undo |state| state.change(Edit::undo);
        on_redo |state| state.change(Edit::redo);
        on_scrub |state, part| state.scrub(part);
        on_scrub_end |state| if std::mem::take(&mut state.resume) { state.play(); };
        on_edge_begin |state| {
            state.pause();
            if let Some(edit) = state.edit_mut() {
                edit.begin_drag();
            }
        };
        on_edge |state, start, part| state.drag_edge(start, part);
        on_edge_end |state| {
            if let Some(edit) = state.edit_mut() {
                edit.end_drag();
            }
            state.refresh();
        };
        on_move_over |state, part| state.move_over(part);
        on_move_drop |state| {
            state.window().set_move_target(-1);
            if let Some(to) = state.move_to.take() {
                state.change(|edit| edit.move_piece(edit.selected, to));
            }
        };
        on_export_open |state| state.open_export();
        on_export_profile |state, discord| {
            state.settings.discord = discord;
            state.settings.save();
            state.show_export();
        };
        on_export_accept |state| state.export();
        on_export_cancel |state| match &state.job {
            Some(job) => job.cancel.store(true, Ordering::Relaxed),
            None => state.window().set_export_step(ExportStep::None),
        };
        on_export_open_video |state| if let Some(path) = &state.exported {
            let _ = Process::new("explorer.exe").arg(path).spawn();
        };
        on_export_open_folder |state| if let Some(path) = &state.exported {
            let _ = Process::new("explorer.exe")
                .raw_arg(format!("/select,\"{}\"", path.display()))
                .spawn();
        };
        on_report_open |state| state.write_report();
        on_report_open_page |state| {
            let text = state.window().get_report_text();
            if !report::open_page(&text) {
                state.say("Could not open the browser");
            }
        };
        on_update_open |state| {
            state.pause();
            let unsaved = state.clips.iter().any(|clip| clip.edit.can_undo());
            state.window().set_update_unsaved(unsaved);
            state.window().set_update_step(UpdateStep::Offer);
        };
        on_update_accept |state| state.download_update();
        on_update_cancel |state| {
            state.stop_update.store(true, Ordering::Relaxed);
            state.window().set_update_step(UpdateStep::None);
        };
    }
}

impl State {
    fn window(&self) -> MainWindow {
        self.window
            .upgrade()
            .expect("the window outlives its state")
    }

    fn edit(&self) -> Option<&Edit> {
        self.active.map(|index| &self.clips[index].edit)
    }

    fn edit_mut(&mut self) -> Option<&mut Edit> {
        self.active.map(|index| &mut self.clips[index].edit)
    }

    fn say(&mut self, text: &str) {
        self.window().set_message(text.into());
        let window = self.window.clone();
        self.message_timer.start(
            slint::TimerMode::SingleShot,
            Duration::from_secs(4),
            move || {
                if let Some(window) = window.upgrade() {
                    window.set_message(SharedString::new());
                }
            },
        );
    }

    /// Only what is heard here. Exports keep the sound of the videos.
    fn show_volume(&self) {
        let volume = if self.settings.muted {
            0.0
        } else {
            self.settings.volume.clamp(0.0, 1.0)
        };
        self.player.set_volume(volume);
        self.window().set_volume(volume);
    }

    // The list of clips.

    fn opened(&mut self, path: &Path, media: Result<Arc<Media>, String>, join: bool) {
        self.opening -= 1;
        self.window().set_loading(self.opening > 0);
        match media {
            Err(error) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                self.say(&format!("{error}: {name}"));
            }
            Ok(media) if join && self.active.is_some() => self.join(media),
            Ok(media) => {
                if let Some(index) = self.clips.iter().position(|clip| clip.media.path == *path) {
                    if self.active.is_none() {
                        self.open(index);
                    }
                    return;
                }
                self.clip_rows.push(ClipItem {
                    thumb: self.thumb_of(&media),
                    duration: whole_time(media.duration).into(),
                    name: file_stem(&media).into(),
                });
                self.clips.push(Clip {
                    edit: Edit::new(media.clone()),
                    media,
                });
                if self.active.is_none() {
                    self.open(self.clips.len() - 1);
                }
            }
        }
    }

    fn set_thumb(&mut self, media: &Arc<Media>, image: Image) {
        let image = slint::Image::from_rgba8(image);
        self.thumbs.insert(media.path.clone(), image.clone());
        let index = self
            .clips
            .iter()
            .position(|clip| clip.media.path == media.path);
        if let Some(index) = index {
            let mut row = self.clip_rows.row_data(index).expect("one row per clip");
            row.thumb = image;
            self.clip_rows.set_row_data(index, row);
        }
        self.refresh();
    }

    fn open(&mut self, index: usize) {
        if index >= self.clips.len() || self.active == Some(index) {
            return;
        }
        self.pause();
        self.active = Some(index);
        self.first_turn = self.player.turn() + 1;
        let window = self.window();
        window.set_picture(slint::Image::default());
        window.set_active(index as i32);
        self.refresh();
        self.show();
    }

    /// Takes a clip off the list. The file stays where it is.
    fn remove(&mut self, index: usize) {
        if index >= self.clips.len() {
            return;
        }
        self.pause();
        let active = self.active.expect("there is always one open");
        self.clips.remove(index);
        self.clip_rows.remove(index);
        if index != active {
            let active = if index < active { active - 1 } else { active };
            self.active = Some(active);
            self.window().set_active(active as i32);
            return;
        }
        self.active = None;
        self.window().set_active(-1);
        if self.clips.is_empty() {
            self.piece_rows.clear();
        } else {
            self.open(index.min(self.clips.len() - 1));
        }
    }

    fn join(&mut self, media: Arc<Media>) {
        self.change(|edit| {
            edit.join(media);
            true
        });
    }

    // Editing.

    /// Makes a change and shows it. Playback goes on with the new pieces.
    fn change(&mut self, action: impl FnOnce(&mut Edit) -> bool) {
        self.list_was_last = false;
        let Some(edit) = self.edit_mut() else { return };
        if !action(edit) {
            return;
        }
        self.refresh();
        if self.playing {
            self.play();
        } else {
            self.show();
        }
    }

    fn drag_edge(&mut self, start: bool, part: f32) {
        let Some(edit) = self.edit_mut() else { return };
        let index = edit.selected;
        let position = (f64::from(part) * edit.total() as f64) as Us;
        // The edge may leave the piece, so the time is measured from its start.
        let time = edit.pieces()[index].start + position - edit.offset(index);
        let side = if start { Side::Start } else { Side::End };
        edit.drag_edge(index, side, time);
        self.refresh();
        self.show();
    }

    fn move_over(&mut self, part: f32) {
        let Some(edit) = self.edit() else { return };
        let to = edit
            .place((f64::from(part) * edit.total() as f64) as Us)
            .piece;
        self.move_to = (to != edit.selected).then_some(to);
        self.window()
            .set_move_target(self.move_to.map_or(-1, |to| to as i32));
    }

    fn scrub(&mut self, part: f32) {
        self.list_was_last = false;
        if self.playing {
            self.pause();
            self.resume = true;
        }
        if let Some(total) = self.edit().map(Edit::total) {
            self.go_to((f64::from(part) * total as f64) as Us);
        }
    }

    fn go_to(&mut self, position: Us) {
        let Some(edit) = self.edit_mut() else { return };
        edit.position = position.clamp(0, edit.total() - 1);
        edit.selected = edit.place(edit.position).piece;
        self.refresh_position();
        self.show();
    }

    // Playing.

    fn send(&mut self, command: impl FnOnce(Place) -> Command) {
        let Some(edit) = self.edit() else { return };
        let command = command(edit.place(edit.position));
        let pieces = Arc::new(edit.pieces().to_vec());
        self.player.send(pieces, command);
    }

    fn show(&mut self) {
        self.send(Command::Show);
    }

    fn step(&mut self, forward: bool) {
        self.pause();
        self.list_was_last = false;
        self.send(|from| Command::Step { from, forward });
    }

    fn play_pause(&mut self) {
        self.list_was_last = false;
        if self.playing {
            self.pause();
            return;
        }
        let Some(edit) = self.edit_mut() else { return };
        if edit.kept_total() == 0 {
            self.say("There are no pieces left");
            return;
        }
        // At the end, it starts over.
        if edit.kept_total() - edit.kept_before(edit.position) < SECOND / 20 {
            edit.position = 0;
        }
        self.play();
    }

    fn play(&mut self) {
        self.set_playing(true);
        self.send(Command::Play);
    }

    fn pause(&mut self) {
        if self.playing {
            self.set_playing(false);
            self.send(|_| Command::Pause);
        }
    }

    fn set_playing(&mut self, playing: bool) {
        self.playing = playing;
        self.window().set_playing(playing);
    }

    fn on_player(&mut self, turn: u64, event: Event) {
        if turn < self.first_turn || self.active.is_none() {
            return;
        }
        let current = turn == self.player.turn();
        match event {
            Event::Frame { place, image } => {
                #[cfg(debug_assertions)]
                crate::script::IMAGES.fetch_add(1, Ordering::Relaxed);
                // While dragging, an image from a moment ago is better than none.
                self.window().set_picture(slint::Image::from_rgba8(image));
                if current && let Some(edit) = self.edit_mut() {
                    edit.position = edit.position_of(place);
                    edit.selected = place.piece.min(edit.pieces().len() - 1);
                    self.refresh_position();
                }
            }
            Event::Ended if current => self.set_playing(false),
            Event::Unreadable if current => {
                self.set_playing(false);
                report::note("Windows cannot show a video");
                self.say("Windows cannot show this video, but it can be exported");
            }
            _ => {}
        }
    }

    // What the window shows.

    fn refresh(&mut self) {
        let Some(edit) = self.edit() else { return };
        // Only the videos that reach the timeline need their images.
        let missing: Vec<Arc<Media>> = edit
            .pieces()
            .iter()
            .filter(|piece| !self.strips.contains_key(&piece.media.path))
            .map(|piece| piece.media.clone())
            .collect();
        for media in missing {
            let waiting = self.strips.insert(media.path.clone(), Default::default());
            if waiting.is_none() {
                let _ = self.strip_maker.send(media);
            }
        }
        let edit = self.edit().expect("it was open just now");
        let total = edit.total() as f64;
        let mut offset = 0;
        let rows: Vec<PieceItem> = edit
            .pieces()
            .iter()
            .map(|piece| {
                let start = offset;
                offset += piece.len();
                PieceItem {
                    start: (start as f64 / total) as f32,
                    length: (piece.len() as f64 / total) as f32,
                    kept: piece.kept,
                    label: exact_time(piece.len()).into(),
                    thumb: self.thumb_of(&piece.media),
                    strip: self.strips[&piece.media.path].clone(),
                    from: (piece.start as f64 / total) as f32,
                    whole: (piece.media.duration as f64 / total) as f32,
                }
            })
            .collect();
        let window = self.window();
        window.set_can_undo(edit.can_undo());
        window.set_can_redo(edit.can_redo());
        window.set_total(exact_time(edit.kept_total()).into());
        self.piece_rows.set_vec(rows);
        self.refresh_position();
    }

    fn refresh_position(&self) {
        let Some(edit) = self.edit() else { return };
        let window = self.window();
        window.set_playhead((edit.position as f64 / edit.total() as f64) as f32);
        window.set_time(exact_time(edit.kept_before(edit.position)).into());
        window.set_selected(edit.selected as i32);
        window.set_selected_kept(edit.pieces()[edit.selected].kept);
    }

    fn thumb_of(&self, media: &Media) -> slint::Image {
        self.thumbs.get(&media.path).cloned().unwrap_or_default()
    }

    // Exporting.

    fn kept_pieces(&self) -> Vec<Piece> {
        self.edit()
            .map(|edit| edit.kept().cloned().collect())
            .unwrap_or_default()
    }

    fn profile(&self) -> Profile {
        if self.settings.discord {
            DISCORD
        } else {
            Profile::Original
        }
    }

    fn export_folder(&self) -> Option<PathBuf> {
        self.settings
            .folder
            .clone()
            .filter(|folder| folder.is_dir())
            .or_else(|| own_folder(&self.kept_pieces()))
    }

    fn open_export(&mut self) {
        self.pause();
        let pieces = self.kept_pieces();
        let Some(first) = pieces.first() else {
            if self.active.is_some() {
                self.say("There are no pieces left");
            }
            return;
        };
        self.window()
            .set_export_name(format!("{} - moment", file_stem(&first.media)).into());
        self.show_export();
        self.window().set_export_step(ExportStep::Setup);
    }

    fn show_export(&self) {
        let window = self.window();
        let pieces = self.kept_pieces();
        let (Some(discord), Some(original)) = (
            Plan::new(&pieces, DISCORD),
            Plan::new(&pieces, Profile::Original),
        ) else {
            return;
        };
        let weight = |plan: &Plan| format!("≈ {}", megabytes(plan.estimated_bytes()));
        let mut for_discord = weight(&discord);
        // Long videos only fit with a smaller picture.
        if discord.height < original.height {
            for_discord += &format!("   ·   {}P", discord.width.min(discord.height));
        }
        window.set_export_weights(ModelRc::new(VecModel::from_iter([
            SharedString::from(for_discord),
            SharedString::from(weight(&original)),
        ])));
        window.set_export_discord(self.settings.discord);
        let folder = self.export_folder().unwrap_or_default();
        window.set_export_folder(folder.display().to_string().into());
    }

    fn export(&mut self) {
        let window = self.window();
        if self.job.is_some() || window.get_export_step() != ExportStep::Setup {
            return;
        }
        let Some(folder) = self.export_folder() else {
            return;
        };
        let pieces = self.kept_pieces();
        let profile = self.profile();
        let name = export::clean_name(&window.get_export_name());
        window.set_export_progress(0.0);
        window.set_export_detail("PREPARING…".into());
        window.set_export_step(ExportStep::Running);

        let cancel = Arc::new(AtomicBool::new(false));
        let thread = thread::spawn({
            let cancel = cancel.clone();
            move || {
                let started = Instant::now();
                let result =
                    export::export(&pieces, profile, &folder, &name, &cancel, |progress| {
                        let elapsed = started.elapsed();
                        on_window(move |state| state.exporting(progress, elapsed));
                    });
                on_window(move |state| state.export_ended(result));
            }
        });
        self.job = Some(Job { cancel, thread });
    }

    fn exporting(&self, progress: Progress, elapsed: Duration) {
        if self.job.is_none() {
            return;
        }
        let window = self.window();
        window.set_export_progress(progress.done);
        let mut detail = megabytes(progress.bytes);
        // Too early, a guess would jump around.
        if progress.done > 0.1 && elapsed > Duration::from_secs(1) {
            let left = elapsed.as_secs_f32() * (1.0 - progress.done) / progress.done;
            detail += &format!("   ·   {} S LEFT", left.ceil());
        }
        window.set_export_detail(detail.into());
    }

    fn export_ended(&mut self, result: Result<PathBuf, ExportError>) {
        self.job = None;
        let window = self.window();
        match result {
            Ok(path) => {
                let size = std::fs::metadata(&path).map_or(0, |file| file.len());
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                window.set_export_file(name.as_ref().into());
                window.set_export_detail(megabytes(size).into());
                window.set_export_step(ExportStep::Done);
                self.exported = Some(path);
            }
            Err(ExportError::Cancelled) => {
                window.set_export_step(ExportStep::None);
                self.say(&ExportError::Cancelled.message());
            }
            Err(error) => {
                report::note(&match &error {
                    ExportError::Failed(reason) => format!("export failed: {reason}"),
                    error => format!("export failed: {error:?}"),
                });
                window.set_export_detail(error.message().to_uppercase().into());
                window.set_export_step(ExportStep::Failed);
            }
        }
    }

    fn write_report(&self) {
        let mut videos: Vec<Media> = Vec::new();
        for piece in self.edit().map(Edit::pieces).unwrap_or_default() {
            if videos.len() < 3 && !videos.iter().any(|video| video.path == piece.media.path) {
                videos.push(Media::clone(&piece.media));
            }
        }
        let discord = self.settings.discord;
        thread::spawn(move || {
            let text = report::write(&videos, discord);
            on_window(move |state| {
                state.window().set_report_text(text.into());
                state.window().set_report(true);
            });
        });
    }

    // Updating.

    fn download_update(&mut self) {
        let window = self.window();
        let Some(update) = self.update.clone() else {
            return;
        };
        if window.get_update_step() != UpdateStep::Offer {
            return;
        }
        window.set_update_progress(0.0);
        window.set_update_step(UpdateStep::Running);
        let stop = Arc::new(AtomicBool::new(false));
        self.stop_update = stop.clone();
        let files: Vec<PathBuf> = self
            .clips
            .iter()
            .map(|clip| clip.media.path.clone())
            .collect();
        thread::spawn(move || {
            let result = update::install(&update, &stop, |done| {
                on_window(move |state| state.window().set_update_progress(done));
            })
            .and_then(|()| update::restart(&files));
            on_window(move |state| state.update_ended(result));
        });
    }

    fn update_ended(&mut self, result: Result<(), UpdateError>) {
        let window = self.window();
        match result {
            Ok(()) => {
                let _ = slint::quit_event_loop();
            }
            Err(UpdateError::Cancelled) => {}
            Err(error) => {
                report::note(&format!("update failed: {error:?}"));
                window.set_update_detail(error.message().to_uppercase().into());
                window.set_update_step(UpdateStep::Failed);
            }
        }
    }
}

fn own_folder(pieces: &[Piece]) -> Option<PathBuf> {
    Some(pieces.first()?.media.path.parent()?.to_owned())
}

fn file_stem(media: &Media) -> String {
    media
        .path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn whole_time(time: Us) -> String {
    let seconds = (time + SECOND / 2) / SECOND;
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

fn exact_time(time: Us) -> String {
    let tenths = (time + SECOND / 20) / (SECOND / 10);
    format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10)
}

fn megabytes(bytes: u64) -> String {
    let size = bytes as f64 / 1e6;
    if size < 10.0 {
        format!("{size:.1} MB")
    } else {
        format!("{size:.0} MB")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_sizes_read_well() {
        assert_eq!(whole_time(29_999_000), "0:30");
        assert_eq!(whole_time(3_725 * SECOND), "1:02:05");
        assert_eq!(exact_time(59_960_000), "1:00.0");
        assert_eq!(exact_time(8_340_000), "0:08.3");
        assert_eq!(megabytes(9_810_000), "9.8 MB");
        assert_eq!(megabytes(19_698_146), "20 MB");
    }
}
