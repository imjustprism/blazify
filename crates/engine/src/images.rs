//! The cover image cache: a few threads that download covers into a folder
//! and tell the UI which ones are on disk.
//!
//! The newest request is served first, so the covers of what the listener
//! just opened do not wait behind a whole library.

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread;

use blazify_model::ImageKey;
use blazify_spotify_web::Client;

use crate::Event;

/// Covers downloaded at the same time.
const DOWNLOAD_THREADS: usize = 8;
/// Most covers kept on disk and tracked.
const MAX_CACHED_IMAGES: usize = 50_000;
/// Most covers one download thread reports to the UI in one event.
const ANNOUNCE_BATCH: usize = 32;
/// Suffix of a cover that is still being written.
const PARTIAL_SUFFIX: &str = ".part";

/// What the lock guards.
#[derive(Default)]
struct Queue {
    /// The requests still to download, oldest first. The last one is served first.
    batches: Vec<VecDeque<ImageKey>>,
    /// The covers on disk, being downloaded or waiting in a batch.
    known: HashSet<ImageKey>,
    /// Set when the engine is gone and the download threads must stop.
    closed: bool,
}

impl Queue {
    /// Takes the next cover to download, newest request first.
    fn pop(&mut self) -> Option<ImageKey> {
        while let Some(batch) = self.batches.last_mut() {
            if let Some(key) = batch.pop_front() {
                return Some(key);
            }
            self.batches.pop();
        }
        None
    }
}

/// What the image threads share.
struct Shared {
    /// The folder covers are kept in.
    folder: PathBuf,
    /// The client for the image host.
    client: Client,
    /// Where events for the UI go.
    events: async_channel::Sender<Event>,
    /// The requests and the known covers.
    queue: Mutex<Queue>,
    /// Wakes the download threads when a request arrives or the queue closes.
    wake: Condvar,
}

impl Shared {
    /// Locks the queue. A thread that panicked while holding the lock left
    /// plain data behind, so the data is still used.
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Tells the UI that `keys` are on disk. Returns `false` when the UI is gone.
    fn announce(&self, keys: Vec<ImageKey>) -> bool {
        keys.is_empty() || self.events.send_blocking(Event::ImagesReady(keys)).is_ok()
    }

    /// Waits for the next cover to download, `None` when the queue closed.
    fn next(&self) -> Option<ImageKey> {
        let mut queue = self.lock();
        loop {
            if let Some(key) = queue.pop() {
                return Some(key);
            }
            if queue.closed {
                return None;
            }
            queue = self
                .wake
                .wait(queue)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Downloads one cover and moves it into place. Returns whether it is on disk.
    fn fetch(&self, key: &ImageKey) -> bool {
        let Ok(bytes) = self.client.image(key) else {
            return false;
        };
        let target = image_path(&self.folder, key);
        let partial = self
            .folder
            .join(format!("{}{PARTIAL_SUFFIX}", key.as_str()));
        fs::write(&partial, bytes)
            .and_then(|()| fs::rename(&partial, &target))
            .is_ok()
    }

    /// Downloads covers until the queue closes or the UI is gone. Covers are
    /// reported in batches, and whatever is done when the queue runs dry.
    fn download(&self) {
        let mut done = Vec::with_capacity(ANNOUNCE_BATCH);
        loop {
            let waiting = self.lock().pop();
            let key = if let Some(key) = waiting {
                key
            } else {
                if !self.announce(std::mem::take(&mut done)) {
                    return;
                }
                let Some(key) = self.next() else {
                    return;
                };
                key
            };
            if self.fetch(&key) {
                done.push(key);
            } else {
                self.lock().known.remove(&key);
            }
            if done.len() >= ANNOUNCE_BATCH && !self.announce(std::mem::take(&mut done)) {
                return;
            }
        }
    }

    /// Reads which covers are already in the folder and tells the UI.
    /// Returns `false` when the UI is gone.
    fn scan(&self) -> bool {
        let Ok(entries) = fs::read_dir(&self.folder) else {
            return true;
        };
        let keys: Vec<ImageKey> = entries
            .filter_map(Result::ok)
            .filter_map(|entry| ImageKey::parse(entry.file_name().to_str()?).ok())
            .take(MAX_CACHED_IMAGES)
            .collect();
        self.lock().known.extend(keys.iter().cloned());
        self.announce(keys)
    }

    /// Queues the covers of `keys` that are not known yet, ahead of older requests.
    fn request(&self, keys: Vec<ImageKey>) {
        let mut queue = self.lock();
        let room = MAX_CACHED_IMAGES.saturating_sub(queue.known.len());
        let mut batch = VecDeque::new();
        for key in keys {
            if batch.len() >= room {
                break;
            }
            if !queue.known.contains(&key) {
                queue.known.insert(key.clone());
                batch.push_back(key);
            }
        }
        if !batch.is_empty() {
            queue.batches.push(batch);
            drop(queue);
            self.wake.notify_all();
        }
    }
}

/// The image threads, before they run.
pub(crate) struct ImageWorker {
    /// What the threads share.
    shared: Arc<Shared>,
}

impl ImageWorker {
    /// Returns a worker that keeps covers in `folder`.
    pub(crate) fn new(
        folder: PathBuf,
        events: async_channel::Sender<Event>,
        client: Client,
    ) -> Self {
        let shared = Shared {
            folder,
            client,
            events,
            queue: Mutex::default(),
            wake: Condvar::new(),
        };
        Self {
            shared: Arc::new(shared),
        }
    }

    /// Runs until the engine or the UI is gone.
    pub(crate) fn run(self, wanted: &mpsc::Receiver<Vec<ImageKey>>) {
        let shared = &self.shared;
        if !shared.scan() {
            return;
        }
        thread::scope(|scope| {
            for _ in 0..DOWNLOAD_THREADS {
                scope.spawn(|| shared.download());
            }
            while let Ok(keys) = wanted.recv() {
                shared.request(keys);
            }
            shared.lock().closed = true;
            shared.wake.notify_all();
        });
    }
}

/// Returns where the cover `key` is kept inside `folder`.
pub fn image_path(folder: &Path, key: &ImageKey) -> PathBuf {
    folder.join(key.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(text: &str) -> ImageKey {
        ImageKey::parse(text).unwrap()
    }

    #[test]
    fn the_newest_request_is_served_first_and_each_in_its_own_order() {
        let mut queue = Queue::default();
        queue.batches.push([key("old1"), key("old2")].into());
        queue.batches.push([key("new1"), key("new2")].into());
        let served: Vec<_> = std::iter::from_fn(|| queue.pop()).collect();
        assert_eq!(
            served,
            vec![key("new1"), key("new2"), key("old1"), key("old2")]
        );
        assert_eq!(queue.batches.len(), 0);
    }
}
