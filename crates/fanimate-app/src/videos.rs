//! Video layers in the app: reading a clip and building its proxy off the UI
//! thread, finding the files of a project that was opened, handing frames to
//! the canvas and sound to playback, and the small window that shows progress.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use eframe::egui;
use fanimate_core::video::is_unread;
use fanimate_core::{Document, LayerId, LayerKind, Video};
use fanimate_editor::{StatusKind, VideoFile};
use fanimate_export::sound::{Decoded, decode};
use fanimate_export::video::player::Player;
use fanimate_export::video::{self, VideoError, proxy};

use crate::app::Shell;

/// How often the progress of a video being prepared is drawn.
const PROGRESS_EVERY: Duration = Duration::from_millis(250);

/// How often a missing file is looked for again.
const LOOK_AGAIN: Duration = Duration::from_secs(3);

/// The project a job belongs to, so its result lands in that one.
#[derive(Clone, PartialEq, Eq)]
struct Project(String, Option<PathBuf>);

impl Project {
    fn of(shell: &Shell) -> Self {
        Self(shell.editor.doc.name.clone(), shell.editor.path.clone())
    }
}

#[derive(Clone)]
enum Purpose {
    /// Add a video layer.
    Import(Project),
    /// Point a layer at another file.
    Relink(Project, LayerId),
    /// The cache is gone: build it again for a layer that is there.
    Rebuild,
    /// An importer placed the clip without reading it: read the file and
    /// give the waiting layers its facts.
    Read(String),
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
        self.queue.clear();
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
    finish(shell);
    place(shell);
    if !shell.docs.home_front() {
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
                Purpose::Rebuild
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
        Ok(r) => r,
        Err(std::sync::mpsc::TryRecvError::Empty) => return,
        Err(_) => Err(VideoError::Ffmpeg("the work stopped unexpectedly".into())),
    };
    let Some(job) = shell.videos.job.take() else {
        return;
    };
    let Order { path, purpose } = job.order;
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
            if !matches!(purpose, Purpose::Rebuild) {
                shell.videos.waiting.push((purpose, built));
            }
        }
        Err(VideoError::Cancelled) => {
            forget_preparing(&mut shell.videos, "Cancelled");
            shell.editor.set_status(StatusKind::Info, "Video cancelled");
        }
        // an MP4 holding only sound comes in as sound, and says so
        Err(VideoError::NoPicture) if matches!(purpose, Purpose::Import(_)) => {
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
        Err(e) => {
            forget_preparing(&mut shell.videos, &e.to_string());
            shell
                .editor
                .set_status(StatusKind::Error, format!("Could not import {name}: {e}"));
        }
    }
}

/// A rebuild that ended badly is not tried again until the project is
/// reopened or relinked.
fn forget_preparing(videos: &mut Videos, why: &str) {
    for state in videos.clips.values_mut() {
        if matches!(state, Clip::Preparing) && videos.queue.is_empty() {
            *state = Clip::Failed(why.to_owned());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_holds_an_edit_and_not_the_reading_of_a_placed_clip() {
        let project = Project("p".into(), None);
        assert!(waits(&Purpose::Import(project), true));
        assert!(!waits(&Purpose::Read("0-ab".into()), true));
    }
}
