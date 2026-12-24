//! 2-garages-pengvin — file watcher probe v0.2 (opens + story000.rpf reads).
//!
//! v0.1 recorded every path the title opens. v0.2 also claims `story000.rpf`
//! (the 20 GB archive holding `catalog_sp.rpf` and `script_data.rpf` as nested
//! entries) and records every read of it: path kind, compression, offset,
//! source size and destination size. The destination size of a read over one
//! of the two nested archives says whether the title is served decoded bytes
//! (PSIN sizes 11370040 / 24840) or raw stored bytes (5898608 / 12304), which
//! decides where the two-car-garages patch can be applied.
//!
//! The claim is transparent: every read runs PLAN_AS_USUAL and `after_read` is
//! absent, so the host serves the file's bytes unchanged.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::atomic::{AtomicU64, Ordering};

use pengvin_mod::events::{FileWatcher, ReadInfo, ReadPlan};
use pengvin_mod::{Host, LogLevel, NativeMod, declare_mod};

/// Buffered log lines, filled on load threads and drained to disk on the
/// script thread in `tick`. A `Mutex<Vec<_>>` keeps the callbacks
/// allocation-light and panic-free.
static BUF: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// The log file, opened once in `init`.
static LOG: Mutex<Option<File>> = Mutex::new(None);
/// Total opens observed (for the shutdown summary).
static OPENS: AtomicU64 = AtomicU64::new(0);
/// Claim tokens handed out, one per open of a claimed file.
static TOKENS: AtomicU64 = AtomicU64::new(0);
/// Total reads of claimed files.
static READS: AtomicU64 = AtomicU64::new(0);
/// Reads recorded under the free cap.
static FREE_LOGGED: AtomicU64 = AtomicU64::new(0);
/// Reads recorded for overlapping the target ranges.
static RANGE_LOGGED: AtomicU64 = AtomicU64::new(0);
/// Overlapping reads dropped after the range cap.
static RANGE_SUPPRESSED: AtomicU64 = AtomicU64::new(0);

/// The first reads of a claimed file are recorded whole, to see the boot
/// pattern (header, TOC, then data).
const FREE_CAP: u64 = 600;
/// Reads overlapping the target ranges are always recorded, up to this many.
const RANGE_CAP: u64 = 4000;
/// Names are logged up to this many bytes.
const NAME_CAP: usize = 160;

/// Ranges of `story000.rpf` holding the two nested archives of interest:
/// `f2ff6f6f5c5564c9.rpf` (catalog_sp, the item database) and
/// `98b264c880a63667.rpf` (script_data, the real-estate data).
const RANGES: &[(u64, u64)] = &[
    (14_347_689_984, 14_353_592_736), // catalog archive: offset, stored size
    (16_100_503_552, 16_104_042_896), // script_data archive
];

fn overlaps(offset: u64, span: u64) -> bool {
    let end = offset.saturating_add(span);
    RANGES
        .iter()
        .any(|&(start, stop)| offset < stop && end > start)
}

/// Lock a static mutex, recovering from poisoning instead of panicking. A panic
/// inside a watcher callback would abort the game, so we never unwrap a lock.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// `on_open`: record the path; claim `story000.rpf` so its reads are recorded.
/// Other files are never claimed. A claim runs every read as usual with no
/// `after_read`, so it cannot perturb the bytes the title receives.
unsafe extern "C" fn on_open(
    _user: usize,
    path: *const u8,
    path_len: usize,
    file_len: u64,
) -> u64 {
    // SAFETY: the host guarantees `path` points to `path_len` readable bytes for
    // the duration of the call (ABI v1 file-watcher contract).
    let path_bytes = unsafe { std::slice::from_raw_parts(path, path_len) };
    let path = String::from_utf8_lossy(path_bytes);
    let _ = OPENS.fetch_add(1, Ordering::Relaxed);
    lock(&BUF).push(format!("OPEN\t{file_len}\t{path}"));
    let lower = path.to_lowercase();
    let last = lower.rsplit(['/', '\\']).next().unwrap_or("");
    if last == "story000.rpf" {
        // A unique token per open, so the two handles of a file (DirectStorage
        // file and plain header handle) never share one.
        TOKENS.fetch_add(1, Ordering::Relaxed) + 1
    } else {
        0
    }
}

/// `on_close`: record that a claimed file's handles and in-flight reads ended.
unsafe extern "C" fn on_close(_user: usize, token: u64) {
    lock(&BUF).push(format!("CLOSE\t{token}"));
}

/// `before_read`: record the read descriptor, run the read as usual. Only
/// fires for claimed files (`story000.rpf`).
unsafe extern "C" fn before_read(
    _user: usize,
    _token: u64,
    read: *const ReadInfo,
) -> ReadPlan {
    // SAFETY: the host lends `read` for this call only.
    let read = unsafe { &*read };
    let _ = READS.fetch_add(1, Ordering::Relaxed);
    let hit = overlaps(read.offset, read.source_size);
    let log = if hit {
        RANGE_LOGGED.fetch_add(1, Ordering::Relaxed) < RANGE_CAP
    } else {
        FREE_LOGGED.fetch_add(1, Ordering::Relaxed) < FREE_CAP
    };
    if !log {
        if hit {
            RANGE_SUPPRESSED.fetch_add(1, Ordering::Relaxed);
        }
        return ReadPlan::as_usual(0);
    }
    let mut line = format!(
        "READ\tkind={}\tcomp={:#x}\toff={}\tsrc={}\tdst={}",
        read.path_kind,
        read.compression,
        read.offset,
        read.source_size,
        read.destination_size,
    );
    // SAFETY: `name` points to `name_len` bytes the host keeps for the call.
    if let Some(name) = unsafe { read.name_str() } {
        if !name.is_empty() {
            line.push_str("\tname=");
            let bytes = name.len().min(NAME_CAP);
            line.push_str(&name[..bytes]);
        }
    }
    lock(&BUF).push(line);
    ReadPlan::as_usual(0)
}

struct WatcherMod {
    host: Host,
    watch_handle: AtomicU64,
    log_path: String,
}

impl NativeMod for WatcherMod {
    fn init(host: Host) -> Result<Self, String> {
        // Pick the first writable base dir for the log.
        let mut log_path = String::new();
        let mut file = None;
        for base in [host.mod_dir(), host.data_dir(), "/tmp"] {
            if base.is_empty() {
                continue;
            }
            let cand = format!("{base}/watcher-v02.log");
            match OpenOptions::new().create(true).append(true).open(&cand) {
                Ok(f) => {
                    log_path = cand;
                    file = Some(f);
                    break;
                }
                Err(_) => continue,
            }
        }
        let Some(mut file) = file else {
            return Err(
                "watcher: could not open watcher-v02.log in mod dir, data dir, or /tmp"
                    .to_string(),
            );
        };
        let _ = writeln!(file, "=== 2-garages watcher probe v0.2 active ===");
        let _ = file.flush();
        *lock(&LOG) = Some(file);

        // Clean state (matters if the mod is re-enabled without a restart).
        lock(&BUF).clear();
        OPENS.store(0, Ordering::Relaxed);
        TOKENS.store(0, Ordering::Relaxed);
        READS.store(0, Ordering::Relaxed);
        FREE_LOGGED.store(0, Ordering::Relaxed);
        RANGE_LOGGED.store(0, Ordering::Relaxed);
        RANGE_SUPPRESSED.store(0, Ordering::Relaxed);

        // Register the watcher: claim story000.rpf, record its reads, serve
        // nothing of our own (`after_read` absent = host default).
        let watcher = FileWatcher {
            size: FileWatcher::SIZE_V1_6,
            on_open: Some(on_open),
            on_close: Some(on_close),
            before_read: Some(before_read),
            after_read: None,
            on_object: None,
        };
        let handle = host
            .world()
            .watch_files(&watcher, 0)
            .ok_or_else(|| {
                "watcher: host refused watch_files (no file-watcher support?)".to_string()
            })?;
        host.log(
            LogLevel::Info,
            &format!("2-garages watcher probe v0.2 active; logging to {log_path}"),
        );
        Ok(Self {
            host,
            watch_handle: AtomicU64::new(handle),
            log_path,
        })
    }

    fn tick(&self, _frame: u32, _dt: f64, _player_ready: bool) {
        // Drain buffered lines to disk + echo a few to the PengVIn log.
        let drained = {
            let mut buf = lock(&BUF);
            if buf.is_empty() {
                return;
            }
            std::mem::take(&mut *buf)
        };
        let mut guard = lock(&LOG);
        if let Some(f) = guard.as_mut() {
            for line in &drained {
                let _ = writeln!(f, "{line}");
            }
            let _ = f.flush();
        }
        drop(guard);
        let mut echoed = 0usize;
        for line in &drained {
            if echoed < 12 {
                self.host.log(LogLevel::Info, &format!("watcher: {line}"));
                echoed += 1;
            }
        }
    }

    fn shutdown(&self) {
        let drained = std::mem::take(&mut *lock(&BUF));
        let mut guard = lock(&LOG);
        if let Some(f) = guard.as_mut() {
            for line in &drained {
                let _ = writeln!(f, "{line}");
            }
            let _ = writeln!(
                f,
                "=== watcher probe shut down; opens: {} reads: {} free-logged: {} range-logged: {} range-suppressed: {} ===",
                OPENS.load(Ordering::Relaxed),
                READS.load(Ordering::Relaxed),
                FREE_LOGGED.load(Ordering::Relaxed),
                RANGE_LOGGED.load(Ordering::Relaxed),
                RANGE_SUPPRESSED.load(Ordering::Relaxed),
            );
            let _ = f.flush();
        }
        drop(guard);
        let handle = self.watch_handle.load(Ordering::Relaxed);
        if handle != 0 {
            let _ = self.host.world().unwatch_files(handle);
        }
        self.host.log(
            LogLevel::Info,
            &format!("2-garages watcher probe v0.2 shut down; log at {}", self.log_path),
        );
    }
}

declare_mod!(WatcherMod);