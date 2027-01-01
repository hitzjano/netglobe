//! Background threads: capture once per second, and the database download.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use crate::capture::Capture;
use crate::geo::{Geo, GeoDb, Progress};
use crate::ipfilter::{self, Scope};
use crate::model::{Connection, Tracker};
use crate::timing::{self, Pings};
use crate::{demo, settings};

const INTERVAL: Duration = Duration::from_secs(1);

pub enum Download {
    Idle,
    Running(Arc<Progress>),
    Failed(String),
}

pub struct Shared {
    pub connections: Mutex<Result<Arc<Vec<Connection>>, String>>,
    pub paused: AtomicBool,
    /// The user has agreed to pings.
    pub ping: AtomicBool,
    pings: Mutex<Pings>,
    pub database: Mutex<Option<Arc<GeoDb>>>,
    pub download: Mutex<Download>,
}

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Starts capturing. `notify` is called after every round.
pub fn start(demo: bool, notify: impl Fn() + Send + 'static) -> Arc<Shared> {
    let shared = Arc::new(Shared {
        connections: Mutex::new(Ok(Arc::default())),
        paused: AtomicBool::new(false),
        ping: AtomicBool::new(false),
        pings: Mutex::default(),
        database: Mutex::new(None),
        download: Mutex::new(Download::Idle),
    });
    let worker = shared.clone();
    thread::Builder::new()
        .name("capture".into())
        .spawn(move || run(demo, &worker, notify))
        .expect("can start a thread");
    if timing::PINGS && !demo {
        let shared = shared.clone();
        thread::Builder::new().name("ping".into()).spawn(move || run_pings(&shared)).expect("can start a thread");
    }
    shared
}

fn run_pings(shared: &Shared) {
    loop {
        thread::sleep(INTERVAL);
        if !shared.ping.load(Relaxed) || shared.paused.load(Relaxed) {
            continue;
        }
        let Ok(connections) = lock(&shared.connections).clone() else { continue };
        let used: Vec<IpAddr> = connections
            .iter()
            .filter(|c| c.ended.is_none() && matches!(c.scope, Scope::Public | Scope::Local))
            .filter_map(|c| c.key.remote.map(|(ip, _)| ip))
            .collect();
        let due = lock(&shared.pings).due(&used, Instant::now());
        let results = timing::ping_all(&due);
        lock(&shared.pings).store(results, Instant::now());
    }
}

fn run(demo: bool, shared: &Shared, notify: impl Fn()) {
    if !demo && let Some(dir) = settings::data_dir() {
        crate::geo::clean_up(&dir);
        *lock(&shared.database) = GeoDb::open(&dir).map(Arc::new);
    }
    let mut capture = Capture::default();
    let mut tracker = Tracker::default();
    let mut locations = Locations::default();
    let mut second = 0;
    loop {
        let started = Instant::now();
        if !shared.paused.load(Relaxed) {
            let result = if demo {
                second += 1;
                Ok(tracker.update(demo::sockets(second), started, demo::locate))
            } else {
                locations.use_database(lock(&shared.database).clone());
                capture.sockets().map(|sockets| tracker.update(sockets, started, |ip| locations.get(ip)))
            };
            let result = result.map(|mut connections| {
                if shared.ping.load(Relaxed) {
                    let pings = lock(&shared.pings);
                    for c in &mut connections {
                        c.ping = c.key.remote.and_then(|(ip, _)| pings.get(ip));
                    }
                }
                connections
            });
            *lock(&shared.connections) = result.map(Arc::new);
            notify();
        }
        thread::sleep(INTERVAL.saturating_sub(started.elapsed()));
    }
}

/// Remembers looked up addresses until the database changes.
#[derive(Default)]
struct Locations {
    database: Option<Arc<GeoDb>>,
    known: HashMap<IpAddr, (Scope, Geo)>,
}

impl Locations {
    fn use_database(&mut self, database: Option<Arc<GeoDb>>) {
        let same = match (&self.database, &database) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        // Also limits the memory on machines that talk to very many addresses.
        if !same || self.known.len() > 20_000 {
            self.known.clear();
        }
        self.database = database;
    }

    fn get(&mut self, ip: IpAddr) -> (Scope, Geo) {
        let database = &self.database;
        self.known
            .entry(ip)
            .or_insert_with(|| {
                let scope = ipfilter::scope(ip);
                let geo = match database {
                    Some(db) if scope == Scope::Public => db.lookup(ip),
                    _ => Geo::default(),
                };
                (scope, geo)
            })
            .clone()
    }
}

pub fn start_download(shared: &Arc<Shared>, notify: impl Fn() + Send + 'static) {
    let progress = Arc::new(Progress::default());
    {
        let mut download = lock(&shared.download);
        if matches!(*download, Download::Running(_)) {
            return;
        }
        *download = Download::Running(progress.clone());
    }
    let shared = shared.clone();
    let work = move || {
        let result = settings::data_dir().ok_or_else(|| "No home folder found".to_owned()).and_then(|dir| {
            crate::geo::download(&dir, &progress)?;
            GeoDb::open(&dir).ok_or_else(|| "The downloaded database cannot be opened".to_owned())
        });
        *lock(&shared.download) = match result {
            Ok(db) => {
                *lock(&shared.database) = Some(Arc::new(db));
                Download::Idle
            }
            Err(_) if progress.cancel.load(Relaxed) => Download::Idle,
            Err(e) => Download::Failed(e),
        };
        notify();
    };
    thread::Builder::new().name("download".into()).spawn(work).expect("can start a thread");
}
