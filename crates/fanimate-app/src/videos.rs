//! Video layers in the app: reading a clip and building its proxy off the UI
//! thread, finding the files of a project that was opened, handing frames to
//! the canvas and sound to playback, and the small window that shows progress.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui;
use fanimate_core::video::is_unread;
use fanimate_core::{Document, LayerId, LayerKind, Video};
use fanimate_editor::{StatusKind, VideoFile};
use fanimate_export::sound::{Decoded, decode};
use fanimate_export::video::player::Player;
use fanimate_export::video::{self, VideoError, proxy};
use serde_json::{Value, json};

use crate::app::Shell;
use crate::assistant::{self, Origin};

/// How often the progress of a video being prepared is drawn.
const PROGRESS_EVERY: Duration = Duration::from_millis(250);

/// How often a missing file is looked for again.
const LOOK_AGAIN: Duration = Duration::from_secs(3);

/// How long the Assistant's call waits for a clip before it is told that the
/// video is still being prepared. Callers give up after two minutes.
const ANSWER_BY: Duration = Duration::from_secs(90);

/// The project a job belongs to, so its result lands in that one: its tab,
/// which saving or renaming it does not change.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Project(Option<u64>);

impl Project {
    fn of(shell: &Shell) -> Self {
        Self(shell.docs.active_id())
    }
}

/// An attached video the Assistant was asked to put on the canvas.
#[derive(Clone)]
pub struct Ask {
    pub name: Option<String>,
    pub origin: Origin,
    pub request: Value,
    /// Gone once the call has been answered.
    pub reply: Option<Sender<Option<String>>>,
    /// How often Stop had been pressed when it was asked for.
    pub stops: u32,
    /// The conversation that asked.
    pub session: u32,
    pub since: Instant,
}

impl Ask {
    fn answer(&mut self, result: Result<Value, (&'static str, String)>) {
        if let Some(reply) = self.reply.take() {
            let _ = reply.send(assistant::calls::line(&self.request, result));
        }
    }

    /// Say that it is still on the way, once it has taken too long to wait for.
    fn answer_if_slow(&mut self, now: Instant) {
        if now.duration_since(self.since) >= ANSWER_BY {
            self.answer(Ok(json!({
                "preparing": "The video is still being prepared. It goes on the canvas by itself when it is ready. Do not place it again."
            })));
        }
    }
}

#[derive(Clone)]
enum Purpose {
    /// Add a video layer.
    Import(Project),
    /// Add one the Assistant was asked for, and answer it.
    Asked(Project, Box<Ask>),
    /// Point a layer at another file.
    Relink(Project, LayerId),
    /// The cache is gone: build it again for a layer that is there.
    Rebuild(String),
    /// An importer placed the clip without reading it: read the file and
    /// give the waiting layers its facts.
    Read(String),
}

impl Purpose {
    /// The project the result is for, when it is for one.
    fn project(&self) -> Option<Project> {
        match self {
            Self::Import(p) | Self::Relink(p, _) | Self::Asked(p, _) => Some(*p),
            Self::Rebuild(_) | Self::Read(_) => None,
        }
    }

    /// The clip already in a project that this job is preparing.
    fn placed(&self) -> Option<&str> {
        match self {
            Self::Rebuild(f) | Self::Read(f) => Some(f),
            _ => None,
        }
    }
}

struct Order {
    path: PathBuf,
    purpose: Purpose,
}

/// What a finished job read.
struct Built {
    file: VideoFile,
    sound: Option<Arc<Decoded>>,
}

struct Job {
    order: Order,
    progress: Arc<AtomicU32>,
    cancel: Arc<AtomicBool>,
    done: Receiver<Result<Built, VideoError>>,
}

/// What is known about a clip a project uses.
#[derive(Clone)]
pub enum Clip {
    Ready,
    Preparing,
    Missing,
    Failed(String),
}

#[derive(Default)]
pub struct Videos {
    cache: Option<PathBuf>,
    player: Option<Arc<Player>>,
    job: Option<Job>,
    queue: VecDeque<Order>,
    clips: HashMap<String, Clip>,
    /// Clips whose sound playback has, and those being read.
    sounds: HashSet<String>,
    /// When the missing files were last looked for.
    looked: Option<Instant>,
    /// Clips whose own file is not where it was: the preview may still play
    /// from the cache, but an export needs the file.
    gone: HashSet<String>,
    loading: Vec<(String, Receiver<Option<Arc<Decoded>>>)>,
    /// A finished import waiting for its project to come to the front.
    waiting: Vec<(Purpose, Built)>,
    /// Files with no picture, to come in as sound once their project is in
    /// front.
    sound_only: Vec<(Project, PathBuf)>,
    /// The front tab and chosen FFmpeg when a failed clip was last given up.
    tried: (Option<u64>, Option<PathBuf>),
}

impl Videos {
    pub fn new(ctx: &egui::Context) -> Self {
        let cache = crate::data::dir().map(|d| d.join("video-cache"));
        let player = cache.as_ref().map(|dir| {
            let ctx = ctx.clone();
            Arc::new(Player::new(dir.clone(), move || ctx.request_repaint()))
        });
        Self {
            cache,
            player,
            ..Self::default()
        }
    }

    pub fn player(&self) -> Option<Arc<Player>> {
        self.player.clone()
    }

    /// How far the job in hand is, for the taskbar.
    pub fn progress(&self) -> Option<f32> {
        self.job
            .as_ref()
            .map(|j| j.progress.load(Ordering::Relaxed) as f32 / 1000.0)
    }

    /// The name of the clip being prepared, how far it is, and how many
    /// wait behind it.
    pub fn preparing(&self) -> Option<(String, f32, usize)> {
        let job = self.job.as_ref()?;
        let name = job
            .order
            .path
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_default();
        Some((name, self.progress()?, self.queue.len()))
    }

    /// Stop the clip being prepared, and those behind it.
    pub fn cancel(&mut self) {
        if let Some(job) = &self.job {
            job.cancel.store(true, Ordering::Relaxed);
        }
        for mut order in self.queue.drain(..) {
            if let Purpose::Asked(_, ask) = &mut order.purpose {
                ask.answer(Err(("unavailable", "stopped by the user".into())));
            }
            give_up(&mut self.clips, &order.purpose, "Cancelled");
        }
    }

    /// Drop the work for projects that have been closed.
    fn drop_closed(&mut self, open: impl Fn(u64) -> bool) {
        let gone = |p: Option<Project>| p.and_then(|p| p.0).is_some_and(|id| !open(id));
        let closed = |purpose: &mut Purpose| {
            let gone = gone(purpose.project());
            if gone && let Purpose::Asked(_, ask) = purpose {
                ask.answer(Err(("not_found", "the project was closed".into())));
            }
            gone
        };
        if let Some(job) = &mut self.job
            && closed(&mut job.order.purpose)
        {
            job.cancel.store(true, Ordering::Relaxed);
        }
        self.queue.retain_mut(|o| !closed(&mut o.purpose));
        self.waiting.retain_mut(|w| !closed(&mut w.0));
        self.sound_only.retain(|s| !gone(Some(s.0)));
    }

    /// A clip that failed is tried again when its project comes forward or
    /// another FFmpeg is chosen.
    fn retry_failed(&mut self, tried: (Option<u64>, Option<PathBuf>)) {
        if self.tried != tried {
            self.tried = tried;
            self.clips.retain(|_, c| !matches!(c, Clip::Failed(_)));
        }
    }

    fn answer_slow(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let purposes = self
            .job
            .iter_mut()
            .map(|j| &mut j.order.purpose)
            .chain(self.queue.iter_mut().map(|o| &mut o.purpose))
            .chain(self.waiting.iter_mut().map(|w| &mut w.0));
        for purpose in purposes {
            if let Purpose::Asked(_, ask) = purpose
                && ask.reply.is_some()
            {
                ask.answer_if_slow(now);
                ctx.request_repaint_after(Duration::from_secs(1));
            }
        }
    }

    /// Whether the clip's own file could not be found at the last look.
    pub fn gone(&self, fingerprint: &str) -> bool {
        self.gone.contains(fingerprint)
    }

    pub fn state(&self, fingerprint: &str) -> Option<&Clip> {
        self.clips.get(fingerprint)
    }

    fn start(&mut self, order: Order, ffmpeg: Option<&Path>, ctx: &egui::Context) {
        let Some(cache) = self.cache.clone() else {
            return;
        };
        let progress = Arc::new(AtomicU32::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, done) = channel();
        let (path, chosen) = (order.path.clone(), ffmpeg.map(Path::to_path_buf));
        let (shown, stop, ctx) = (progress.clone(), cancel.clone(), ctx.clone());
        std::thread::spawn(move || {
            let result = build(chosen.as_deref(), &path, &cache, &mut |at| {
                shown.store((at * 1000.0) as u32, Ordering::Relaxed);
                // a picture for every frame read would keep the editor busy
                ctx.request_repaint_after(PROGRESS_EVERY);
                !stop.load(Ordering::Relaxed)
            });
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        self.job = Some(Job {
            order,
            progress,
            cancel,
            done,
        });
    }
}

/// Read the file at `path` and make its proxy, unless the cache has it.
fn build(
    ffmpeg: Option<&Path>,
    path: &Path,
    cache: &Path,
    progress: &mut dyn FnMut(f32) -> bool,
) -> Result<Built, VideoError> {
    let ffmpeg = fanimate_export::ffmpeg::find(ffmpeg).ok_or(VideoError::NoFfmpeg)?;
    let probe = video::probe(&ffmpeg, path)?;
    let fingerprint = video::fingerprint(path)?;
    if !proxy::is_built(cache, &fingerprint, probe.sound) {
        proxy::prune(cache, proxy::CACHE_LIMIT, std::slice::from_ref(&fingerprint));
        proxy::build(&ffmpeg, path, &probe, cache, &fingerprint, progress)?;
    }
    let sound = proxy::sound_path(cache, &fingerprint)
        .filter(|_| probe.sound)
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| decode(&b))
        .map(Arc::new);
    Ok(Built {
        file: VideoFile {
            source: path.display().to_string(),
            fingerprint,
            pixels: [probe.width, probe.height],
            fps: probe.fps,
            duration: probe.duration,
            sound: probe.sound,
        },
        sound,
    })
}

/// Whether FFmpeg is there, saying where to set it up when it is not.
fn has_ffmpeg(shell: &mut Shell) -> bool {
    if fanimate_export::ffmpeg::find(shell.video.chosen.as_deref()).is_some() {
        return true;
    }
    shell
        .editor
        .set_status(StatusKind::Error, VideoError::NoFfmpeg.to_string());
    shell.ui.show_preferences = true;
    shell.ui.prefs_page = crate::dialogs::PrefsPage::Video;
    false
}

/// Import the video at `path` into the front project.
pub fn import(shell: &mut Shell, path: &Path) -> bool {
    if !has_ffmpeg(shell) {
        return false;
    }
    let purpose = Purpose::Import(Project::of(shell));
    shell.videos.queue.push_back(Order {
        path: path.to_path_buf(),
        purpose,
    });
    true
}

/// Put an attached video on the canvas for the Assistant, answering its call
/// when the layer is there. An error means nothing was started.
pub fn place_for_assistant(shell: &mut Shell, path: &Path, ask: Ask) -> Result<(), Box<(String, Ask)>> {
    if shell.videos.cache.is_none() {
        return Err(Box::new(("there is nowhere to prepare the video".into(), ask)));
    }
    if fanimate_export::ffmpeg::find(shell.video.chosen.as_deref()).is_none() {
        return Err(Box::new((VideoError::NoFfmpeg.to_string(), ask)));
    }
    // the chat's own project, which is not the tab in front when it works behind
    let purpose = Purpose::Asked(Project(shell.assistant.project), Box::new(ask));
    shell.videos.queue.push_back(Order {
        path: path.to_path_buf(),
        purpose,
    });
    Ok(())
}

/// Ask for the file of video layer `id` again.
pub fn relink_dialog(shell: &mut Shell, id: LayerId) {
    if shell.editor.editing_blocked() || !has_ffmpeg(shell) {
        return;
    }
    let Some(path) = rfd::FileDialog::new()
        .set_title("Relink video")
        .add_filter("Video", &video::VIDEO_EXTENSIONS)
        .pick_file()
    else {
        return;
    };
    let purpose = Purpose::Relink(Project::of(shell), id);
    shell.videos.queue.push_back(Order { path, purpose });
}

fn video_layers(doc: &Document) -> Vec<Video> {
    let mut out = Vec::new();
    doc.walk(|l| {
        if let LayerKind::Video(v) = &l.kind {
            out.push(v.clone());
        }
    });
    out
}

/// Whether the file named by a video layer is where it says, or beside the
/// project.
pub fn has_source(source: &str, beside: Option<&Path>) -> bool {
    let name = source.rsplit(['/', '\\']).next().unwrap_or_default();
    (name != source && Path::new(source).is_file()) || beside.is_some_and(|d| d.join(name).is_file())
}

/// Once a frame: take in finished work, and see that every video layer of the
/// front project has its proxy and sound.
pub fn poll(ctx: &egui::Context, shell: &mut Shell) {
    fanimate_export::ffmpeg::prefer(shell.video.chosen.as_deref());
    let docs = &shell.docs;
    shell.videos.drop_closed(|id| docs.contains_id(id));
    finish(shell);
    place(shell);
    shell.videos.answer_slow(ctx);
    if !shell.docs.home_front() {
        let tried = (shell.docs.active_id(), shell.video.chosen.clone());
        shell.videos.retry_failed(tried);
        sync(shell);
    }
    let videos = &mut shell.videos;
    if videos.job.is_none()
        && let Some(order) = videos.queue.pop_front()
    {
        let chosen = shell.video.chosen.clone();
        videos.start(order, chosen.as_deref(), ctx);
    }
}

fn sync(shell: &mut Shell) {
    // only the clips' names are compared each frame; nothing is read unless
    // one is new or was missing a while ago
    let mut wanted = false;
    let mut fingerprints = HashSet::new();
    if shell.videos.looked.is_none_or(|at| at.elapsed() > LOOK_AGAIN) {
        shell.videos.looked = Some(Instant::now());
        shell.videos.clips.retain(|_, c| !matches!(c, Clip::Missing));
        let beside = shell.editor.path.as_deref().and_then(Path::parent);
        shell.videos.gone = video_layers(&shell.editor.doc)
            .into_iter()
            // a network path is never touched without the user asking
            .filter(|v| !video::is_network_path(&v.source) && !has_source(&v.source, beside))
            .map(|v| v.fingerprint)
            .collect();
    }
    shell.editor.doc.walk(|l| {
        if let LayerKind::Video(v) = &l.kind {
            fingerprints.insert(v.fingerprint.clone());
            wanted |= !shell.videos.clips.contains_key(&v.fingerprint);
        }
    });
    // sound of clips this project no longer has is let go
    shell.videos.sounds.retain(|f| fingerprints.contains(f));
    shell.audio.keep_clips(&fingerprints);
    for video in video_layers(&shell.editor.doc) {
        if video.sound
            && matches!(shell.videos.clips.get(&video.fingerprint), Some(Clip::Ready))
            && !shell.videos.sounds.contains(&video.fingerprint)
        {
            load_sound(&mut shell.videos, &video.fingerprint);
        }
    }
    if !wanted {
        return;
    }
    let Some(cache) = shell.videos.cache.clone() else {
        return;
    };
    let project = shell.editor.path.clone();
    for video in video_layers(&shell.editor.doc) {
        let known = shell.videos.clips.get(&video.fingerprint);
        if known.is_some() {
            continue;
        }
        let state = if proxy::is_built(&cache, &video.fingerprint, video.sound) {
            Clip::Ready
        } else if video::is_network_path(&video.source) {
            // a project from elsewhere must not make this computer contact
            // another one by opening it: the user relinks
            Clip::Missing
        } else if let Some(path) = video::locate(&video.source, &video.fingerprint, project.as_deref()) {
            let purpose = if is_unread(&video.fingerprint) {
                Purpose::Read(video.fingerprint.clone())
            } else {
                Purpose::Rebuild(video.fingerprint.clone())
            };
            shell.videos.queue.push_back(Order { path, purpose });
            Clip::Preparing
        } else {
            Clip::Missing
        };
        shell.videos.clips.insert(video.fingerprint, state);
    }
}

fn load_sound(videos: &mut Videos, fingerprint: &str) {
    let Some(path) = videos
        .cache
        .as_ref()
        .and_then(|c| proxy::sound_path(c, fingerprint))
    else {
        return;
    };
    videos.sounds.insert(fingerprint.to_owned());
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let sound = std::fs::read(path).ok().and_then(|b| decode(&b)).map(Arc::new);
        let _ = tx.send(sound);
    });
    videos.loading.push((fingerprint.to_owned(), rx));
}

fn finish(shell: &mut Shell) {
    let mut loaded = Vec::new();
    shell
        .videos
        .loading
        .retain(|(fingerprint, rx)| match rx.try_recv() {
            Ok(sound) => {
                if let Some(sound) = sound {
                    loaded.push((fingerprint.clone(), sound));
                }
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
            Err(_) => false,
        });
    for (fingerprint, sound) in loaded {
        shell.audio.add_clip(fingerprint, sound);
    }
    let Some(job) = &shell.videos.job else {
        return;
    };
    let result = match job.done.try_recv() {
        // Cancel pressed while it was past the point of stopping
        Ok(_) if job.cancel.load(Ordering::Relaxed) => Err(VideoError::Cancelled),
        Ok(r) => r,
        Err(std::sync::mpsc::TryRecvError::Empty) => return,
        Err(_) => Err(VideoError::Ffmpeg("the work stopped unexpectedly".into())),
    };
    let Some(job) = shell.videos.job.take() else {
        return;
    };
    let Order { path, mut purpose } = job.order;
    let name = path
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    match result {
        Ok(built) => {
            let fingerprint = built.file.fingerprint.clone();
            if let Some(player) = &shell.videos.player {
                player.forget(&fingerprint);
            }
            shell.videos.clips.insert(fingerprint.clone(), Clip::Ready);
            if let Some(sound) = &built.sound {
                shell.videos.sounds.insert(fingerprint.clone());
                shell.audio.add_clip(fingerprint, sound.clone());
            }
            if !matches!(purpose, Purpose::Rebuild(_)) {
                shell.videos.waiting.push((purpose, built));
            }
        }
        Err(VideoError::Cancelled) => {
            if let Purpose::Asked(_, ask) = &mut purpose {
                ask.answer(Err(("unavailable", "stopped by the user".into())));
            }
            give_up(&mut shell.videos.clips, &purpose, "Cancelled");
            shell.editor.set_status(StatusKind::Info, "Video cancelled");
        }
        // an MP4 holding only sound comes in as sound, and says so
        Err(VideoError::NoPicture) if matches!(purpose, Purpose::Import(_)) => {
            if let Some(project) = purpose.project() {
                shell.videos.sound_only.push((project, path));
            }
        }
        Err(e) => {
            if let Purpose::Asked(_, ask) = &mut purpose {
                ask.answer(Err(("unavailable", e.to_string())));
            }
            give_up(&mut shell.videos.clips, &purpose, &e.to_string());
            shell
                .editor
                .set_status(StatusKind::Error, format!("Could not import {name}: {e}"));
        }
    }
}

/// A clip whose preparing ended badly says why, until it is tried again.
fn give_up(clips: &mut HashMap<String, Clip>, purpose: &Purpose, why: &str) {
    if let Some(fingerprint) = purpose.placed() {
        clips.insert(fingerprint.to_owned(), Clip::Failed(why.to_owned()));
    }
}

/// Bring in the files that held only sound.
fn place_sounds(shell: &mut Shell) {
    let here = Project::of(shell);
    if shell.videos.sound_only.is_empty() || shell.docs.home_front() || shell.editor.playing {
        return;
    }
    let (now, later): (Vec<_>, Vec<_>) = std::mem::take(&mut shell.videos.sound_only)
        .into_iter()
        .partition(|s| s.0 == here);
    shell.videos.sound_only = later;
    for (_, path) in now {
        let name = path
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_default();
        let imported = std::fs::read(&path)
            .map_err(|e| e.to_string())
            .and_then(|bytes| shell.editor.import_audio(&path.display().to_string(), bytes));
        match imported {
            Ok(_) => shell.editor.set_status(
                StatusKind::Warning,
                format!("{name} has no picture, so it came in as a sound layer"),
            ),
            Err(e) => shell
                .editor
                .set_status(StatusKind::Error, format!("Could not import {name}: {e}")),
        }
    }
}

/// Whether a finished job is held until playback stops: nothing is edited
/// while it plays. Reading the file of a clip that is already placed is no
/// edit, and the clip is silent and blank until it is done.
fn waits(purpose: &Purpose, playing: bool) -> bool {
    playing && !matches!(purpose, Purpose::Read(_))
}

fn place(shell: &mut Shell) {
    place_sounds(shell);
    place_asked(shell);
    if shell.videos.waiting.is_empty() || shell.docs.home_front() {
        return;
    }
    let here = Project::of(shell);
    let mut rest = Vec::new();
    for (purpose, built) in std::mem::take(&mut shell.videos.waiting) {
        if waits(&purpose, shell.editor.playing) {
            rest.push((purpose, built));
            continue;
        }
        let result = match &purpose {
            Purpose::Import(p) if *p == here => shell.editor.import_video(built.file).map(|_| ()),
            Purpose::Relink(p, id) if *p == here => shell.editor.relink_video(*id, built.file),
            // for whichever project is in front: another one asks again
            // when it comes forward
            Purpose::Read(waiting) => {
                shell.editor.resolve_video(waiting, &built.file);
                shell.videos.clips.remove(waiting);
                Ok(())
            }
            _ => {
                rest.push((purpose, built));
                continue;
            }
        };
        if let Err(e) = result {
            shell.editor.set_status(StatusKind::Error, e);
        }
    }
    shell.videos.waiting = rest;
}

/// What a chat asked for goes into that chat's own project, whether or not it
/// is the one in front.
fn place_asked(shell: &mut Shell) {
    let (asked, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut shell.videos.waiting)
        .into_iter()
        .partition(|(purpose, _)| matches!(purpose, Purpose::Asked(..)));
    shell.videos.waiting = rest;
    for (purpose, built) in asked {
        let Purpose::Asked(_, ask) = purpose else { continue };
        let mut ask = *ask;
        let session = ask.session;
        let found = assistant::as_chat(shell, session, |shell| {
            let result = if assistant::stops_of(shell, ask.session) != Some(ask.stops) {
                Err(("unavailable", "stopped by the user".into()))
            } else if let Some(why) = assistant::unavailable(shell) {
                Err(("permission_denied", why))
            } else {
                assistant::calls::place_video(shell, built.file, ask.name.as_deref(), ask.origin)
            };
            ask.answer(result);
        });
        // a closed chat took its agent with it, so nothing waits for an answer
        if !found {
            shell
                .editor
                .set_status(StatusKind::Warning, "A video was not placed: its chat was closed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_or_cancelled_clip_does_not_stay_preparing_or_take_others_with_it() {
        let mut videos = Videos::default();
        for f in ["a", "b"] {
            videos.clips.insert(f.into(), Clip::Preparing);
        }
        videos.queue.push_back(Order {
            path: "b.mp4".into(),
            purpose: Purpose::Rebuild("b".into()),
        });
        give_up(&mut videos.clips, &Purpose::Rebuild("a".into()), "damaged");
        assert!(matches!(videos.clips["a"], Clip::Failed(_)));
        assert!(matches!(videos.clips["b"], Clip::Preparing));
        videos.cancel();
        assert!(matches!(videos.clips["b"], Clip::Failed(_)));
        videos.retry_failed((Some(2), None));
        assert!(videos.clips.is_empty());
    }

    #[test]
    fn work_for_a_closed_project_is_dropped_and_answered() {
        let (reply, answer) = channel();
        let ask = Ask {
            name: None,
            origin: Origin::Assistant,
            request: json!({"jsonrpc": "2.0", "id": 1, "method": "place_video"}),
            reply: Some(reply),
            stops: 0,
            session: 0,
            since: Instant::now(),
        };
        let mut videos = Videos::default();
        videos.queue.push_back(Order {
            path: "a.mp4".into(),
            purpose: Purpose::Asked(Project(Some(1)), Box::new(ask)),
        });
        videos.sound_only.push((Project(Some(2)), "s.mp4".into()));
        videos.drop_closed(|id| id == 2);
        assert!(videos.queue.is_empty() && videos.sound_only.len() == 1);
        assert!(answer.try_recv().unwrap().unwrap().contains("closed"));
    }

    #[test]
    fn a_slow_video_is_answered_before_the_caller_gives_up() {
        let (reply, answer) = channel();
        let since = Instant::now();
        let mut ask = Ask {
            name: None,
            origin: Origin::Assistant,
            request: json!({"jsonrpc": "2.0", "id": 1, "method": "place_video"}),
            reply: Some(reply),
            stops: 0,
            session: 0,
            since,
        };
        ask.answer_if_slow(since + Duration::from_secs(5));
        assert!(answer.try_recv().is_err());
        ask.answer_if_slow(since + ANSWER_BY);
        assert!(answer.try_recv().unwrap().unwrap().contains("preparing"));
        assert!(ask.reply.is_none(), "answered once");
    }

    #[test]
    fn playback_holds_an_edit_and_not_the_reading_of_a_placed_clip() {
        let project = Project(Some(1));
        assert!(waits(&Purpose::Import(project), true));
        assert!(!waits(&Purpose::Read("0-ab".into()), true));
    }
}
