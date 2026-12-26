//! Frames for the canvas: read from proxies on a thread of its own, a few
//! ahead of where the playhead is going, and kept within a fixed amount of
//! memory.
//!
//! [`Player::frame`] never waits. It answers with the frame if it has it and
//! otherwise asks for it; the canvas goes on showing what it had and draws
//! again when told the frame is in.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use super::proxy::{Reader, picture_path};

/// How much memory decoded frames may take.
const BUDGET: usize = 96 * 1024 * 1024;
/// How many frames are read ahead of the one shown.
const AHEAD: usize = 8;

/// One decoded frame.
pub struct Picture {
    /// Different for every picture decoded, so one is uploaded once.
    pub serial: usize,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// A frame of a clip: its fingerprint and the frame's place in the proxy.
type Key = (Arc<str>, usize);

#[derive(Default)]
struct Clip {
    /// Seconds to frame, known once the proxy is open.
    fps: f32,
    len: usize,
    /// The frame last asked for, to read ahead the way the playhead moves.
    last: usize,
    backwards: bool,
}

#[derive(Default)]
struct State {
    clips: HashMap<Arc<str>, Clip>,
    cache: HashMap<Key, Arc<Picture>>,
    /// Keys in the order they were last used, oldest first.
    used: VecDeque<Key>,
    bytes: usize,
    /// Frames to decode: those on screen first.
    now: Vec<Key>,
    ahead: Vec<Key>,
    /// Clips whose proxy could not be read.
    broken: HashSet<Arc<str>>,
    stop: bool,
}

impl State {
    fn touch(&mut self, key: &Key) {
        if let Some(i) = self.used.iter().rposition(|k| k == key) {
            self.used.remove(i);
        }
        self.used.push_back(key.clone());
    }

    fn keep(&mut self, key: Key, picture: Arc<Picture>, budget: usize) {
        self.bytes += picture.rgba.len();
        if let Some(old) = self.cache.insert(key.clone(), picture) {
            self.bytes -= old.rgba.len();
        }
        self.touch(&key);
        while self.bytes > budget && self.used.len() > 1 {
            if let Some(oldest) = self.used.pop_front()
                && let Some(gone) = self.cache.remove(&oldest)
            {
                self.bytes -= gone.rgba.len();
            }
        }
    }
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    cache_dir: PathBuf,
    budget: usize,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        // a panic while holding it leaves a cache, which is safe to go on using
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub struct Player {
    shared: Arc<Shared>,
}

impl Player {
    /// A player of the proxies in `cache_dir`; `ready` is called when a frame
    /// asked for has been decoded.
    pub fn new(cache_dir: PathBuf, ready: impl Fn() + Send + 'static) -> Self {
        Self::with_budget(cache_dir, BUDGET, ready)
    }

    fn with_budget(cache_dir: PathBuf, budget: usize, ready: impl Fn() + Send + 'static) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::default(),
            wake: Condvar::new(),
            cache_dir,
            budget,
        });
        let worker = shared.clone();
        std::thread::spawn(move || decode(&worker, ready));
        Self { shared }
    }

    /// Begin a canvas frame: what was asked for before and not yet decoded is
    /// no longer wanted.
    pub fn begin(&self) {
        let mut s = self.shared.lock();
        s.now.clear();
        s.ahead.clear();
    }

    /// The frame of clip `fingerprint` shown `seconds` in, if it is decoded,
    /// or nothing yet.
    pub fn frame(&self, fingerprint: &str, seconds: f64) -> Option<Arc<Picture>> {
        let mut s = self.shared.lock();
        let name: Arc<str> = match s.clips.get_key_value(fingerprint) {
            Some((k, _)) => k.clone(),
            None => {
                let name: Arc<str> = fingerprint.into();
                if s.broken.contains(&name) {
                    return None;
                }
                let path = picture_path(&self.shared.cache_dir, fingerprint)?;
                // opening reads the header and index only: quick
                let reader = Reader::open(&path).ok()?;
                let clip = Clip {
                    fps: reader.fps,
                    len: reader.len(),
                    ..Clip::default()
                };
                s.clips.insert(name.clone(), clip);
                name
            }
        };
        let clip = s.clips.get_mut(&name)?;
        let index =
            ((seconds * f64::from(clip.fps) + 0.5).floor().max(0.0) as usize).min(clip.len.saturating_sub(1));
        if index != clip.last {
            // a short step back is scrubbing; a long one is a loop or a jump,
            // and playback goes forwards from there
            clip.backwards = index < clip.last && clip.last - index <= AHEAD;
            clip.last = index;
        }
        let (backwards, len) = (clip.backwards, clip.len);
        let key = (name.clone(), index);
        let have = s.cache.get(&key).cloned();
        if have.is_some() {
            s.touch(&key);
        } else {
            s.now.push(key);
        }
        for step in 1..=AHEAD {
            let next = if backwards {
                index.checked_sub(step)
            } else {
                Some(index + step).filter(|i| *i < len)
            };
            let Some(next) = next else { break };
            let key = (name.clone(), next);
            if !s.cache.contains_key(&key) {
                s.ahead.push(key);
            }
        }
        if !s.now.is_empty() || !s.ahead.is_empty() {
            self.shared.wake.notify_one();
        }
        have
    }

    /// Have the frames from `seconds` in ready, without moving from where
    /// the clip is: the start of a loop that is about to come round.
    pub fn expect(&self, fingerprint: &str, seconds: f64) {
        let mut s = self.shared.lock();
        let Some((name, clip)) = s.clips.get_key_value(fingerprint) else {
            return;
        };
        let (name, fps, len) = (name.clone(), clip.fps, clip.len);
        let first = (seconds * f64::from(fps) + 0.5).floor().max(0.0) as usize;
        for index in (first..len).take(AHEAD) {
            let key = (name.clone(), index);
            if s.cache.contains_key(&key) {
                s.touch(&key);
            } else {
                s.ahead.push(key);
            }
        }
        if !s.ahead.is_empty() {
            self.shared.wake.notify_one();
        }
    }

    /// Forget a clip, after its proxy has been built again.
    pub fn forget(&self, fingerprint: &str) {
        let mut s = self.shared.lock();
        s.clips.remove(fingerprint);
        s.broken.remove(fingerprint);
        s.cache.retain(|k, _| &*k.0 != fingerprint);
        s.used.retain(|k| &*k.0 != fingerprint);
        s.bytes = s.cache.values().map(|p| p.rgba.len()).sum();
    }

    /// Bytes of decoded frames held now.
    pub fn memory(&self) -> usize {
        self.shared.lock().bytes
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shared.lock().stop = true;
        self.shared.wake.notify_one();
    }
}

fn decode(shared: &Shared, ready: impl Fn()) {
    static SERIAL: AtomicUsize = AtomicUsize::new(1);
    let mut readers: HashMap<Arc<str>, Reader> = HashMap::new();
    loop {
        let (key, wanted_now) = {
            let mut s = shared.lock();
            loop {
                if s.stop {
                    return;
                }
                if !s.now.is_empty() {
                    break (s.now.remove(0), true);
                }
                if !s.ahead.is_empty() {
                    break (s.ahead.remove(0), false);
                }
                s = shared.wake.wait(s).unwrap_or_else(|e| e.into_inner());
            }
        };
        if shared.lock().cache.contains_key(&key) {
            // read ahead while the canvas was asking for it: say it is in
            if wanted_now {
                ready();
            }
            continue;
        }
        let name = key.0.clone();
        if !readers.contains_key(&name)
            && let Some(path) = picture_path(&shared.cache_dir, &name)
            && let Ok(reader) = Reader::open(&path)
        {
            readers.insert(name.clone(), reader);
        }
        let decoded = readers.get_mut(&name).map(|r| {
            r.frame(key.1).map(|rgba| Picture {
                serial: SERIAL.fetch_add(1, Ordering::Relaxed),
                width: r.width,
                height: r.height,
                rgba,
            })
        });
        match decoded {
            Some(Ok(picture)) => {
                shared.lock().keep(key, Arc::new(picture), shared.budget);
                if wanted_now {
                    ready();
                }
            }
            _ => {
                readers.remove(&name);
                let mut s = shared.lock();
                s.clips.remove(&name);
                s.broken.insert(name);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cache_stays_within_its_budget_and_drops_the_oldest() {
        let mut s = State::default();
        let name: Arc<str> = "aa".into();
        let picture = || {
            Arc::new(Picture {
                serial: 0,
                width: 5,
                height: 5,
                rgba: vec![0; 100],
            })
        };
        for i in 0..5 {
            s.keep((name.clone(), i), picture(), 300);
        }
        assert_eq!((s.bytes, s.cache.len()), (300, 3));
        assert!(!s.cache.contains_key(&(name.clone(), 1)));
        s.touch(&(name.clone(), 2));
        s.keep((name.clone(), 9), picture(), 300);
        assert!(s.cache.contains_key(&(name.clone(), 2)));
        assert!(!s.cache.contains_key(&(name, 3)));
    }

    #[test]
    fn a_frame_read_ahead_while_it_was_asked_for_is_still_announced() {
        let (told, heard) = std::sync::mpsc::channel();
        let player = Player::new(std::env::temp_dir().join("fanimate-no-cache"), move || {
            let _ = told.send(());
        });
        let key: Key = ("aa".into(), 3);
        let picture = Picture {
            serial: 1,
            width: 1,
            height: 1,
            rgba: vec![0; 4],
        };
        {
            let mut s = player.shared.lock();
            s.keep(key.clone(), Arc::new(picture), BUDGET);
            s.now.push(key);
        }
        player.shared.wake.notify_one();
        assert!(heard.recv_timeout(std::time::Duration::from_secs(2)).is_ok());
    }

    #[test]
    fn a_clip_with_no_proxy_is_simply_not_there() {
        let player = Player::new(std::env::temp_dir().join("fanimate-no-cache"), || {});
        assert!(player.frame("aa-1", 0.0).is_none());
        assert!(player.frame("../x", 0.0).is_none());
        assert_eq!(player.memory(), 0);
    }
}
