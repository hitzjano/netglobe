//! Approximate server locations from the DB-IP Lite databases, stored on this computer.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use maxminddb::{Mmap, Reader};
use serde::Deserialize;

const CITY: &str = "dbip-city-lite";
const ASN: &str = "dbip-asn-lite";

#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub lat: f64,
    pub lon: f64,
    pub city: Option<String>,
    pub country: Option<String>,
}

impl Place {
    pub fn name(&self) -> String {
        match (&self.city, &self.country) {
            (Some(city), Some(country)) => format!("{city}, {country}"),
            (Some(name), None) | (None, Some(name)) => name.clone(),
            (None, None) => "Unknown place".into(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Geo {
    pub place: Option<Place>,
    /// Company or provider that runs the network the address belongs to.
    pub network: Option<String>,
}

pub struct GeoDb {
    city: Reader<Mmap>,
    asn: Option<Reader<Mmap>>,
    /// Release of the city database, for example "2026-12".
    pub month: String,
}

#[derive(Deserialize)]
struct Names {
    en: Option<String>,
}

#[derive(Deserialize)]
struct Named {
    names: Option<Names>,
}

#[derive(Deserialize)]
struct Location {
    latitude: Option<f64>,
    longitude: Option<f64>,
}

#[derive(Deserialize)]
struct CityRecord {
    city: Option<Named>,
    country: Option<Named>,
    location: Option<Location>,
}

#[derive(Deserialize)]
struct AsnRecord {
    autonomous_system_organization: Option<String>,
}

impl GeoDb {
    /// Opens the newest downloaded database, `None` if there is no usable one.
    pub fn open(dir: &Path) -> Option<Self> {
        let mut months = months(dir, CITY);
        while let Some(month) = months.pop() {
            if let Ok(city) = open_file(&file(dir, CITY, &month)) {
                let asn = months_newest(dir, ASN).and_then(|m| open_file(&file(dir, ASN, &m)).ok());
                return Some(Self { city, asn, month });
            }
        }
        None
    }

    pub fn has_networks(&self) -> bool {
        self.asn.is_some()
    }

    pub fn lookup(&self, ip: IpAddr) -> Geo {
        let ip = crate::ipfilter::lookup_address(ip);
        let network = self.asn.as_ref().and_then(|db| {
            db.lookup(ip).ok()?.decode::<AsnRecord>().ok()??.autonomous_system_organization.filter(|n| !n.is_empty())
        });
        Geo { place: place(&self.city, ip), network }
    }
}

fn place(db: &Reader<Mmap>, ip: IpAddr) -> Option<Place> {
    let record = db.lookup(ip).ok()?.decode::<CityRecord>().ok()??;
    let location = record.location?;
    let (lat, lon) = (location.latitude?, location.longitude?);
    let name = |n: Option<Named>| n.and_then(|n| n.names).and_then(|n| n.en).filter(|n| !n.is_empty());
    let (city, country) = (name(record.city), name(record.country));
    // 0/0 is in the ocean and means "not known".
    ((lat, lon) != (0.0, 0.0) || country.is_some()).then_some(Place { lat, lon, city, country })
}

fn open_file(path: &Path) -> Result<Reader<Mmap>, String> {
    // SAFETY: the file is in our own data folder and is only ever replaced by renaming, never changed in place.
    unsafe { Reader::open_mmap(path) }.map_err(|e| e.to_string())
}

fn file(dir: &Path, name: &str, month: &str) -> PathBuf {
    dir.join(format!("{name}-{month}.mmdb"))
}

/// Downloaded releases, oldest first.
fn months(dir: &Path, name: &str) -> Vec<String> {
    let mut months: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let file = e.file_name().into_string().ok()?;
            Some(file.strip_prefix(name)?.strip_prefix('-')?.strip_suffix(".mmdb")?.to_owned())
        })
        .collect();
    months.sort();
    months
}

fn months_newest(dir: &Path, name: &str) -> Option<String> {
    months(dir, name).pop()
}

/// Removes everything but the newest release. Called at startup, when no old file is open.
pub fn clean_up(dir: &Path) {
    for name in [CITY, ASN] {
        let mut old = months(dir, name);
        old.pop();
        for month in old {
            let _ = fs::remove_file(file(dir, name, &month));
        }
        let _ = fs::remove_file(dir.join(format!("{name}.part")));
    }
}

#[derive(Default)]
pub struct Progress {
    pub received: AtomicU64,
    pub total: AtomicU64,
    pub cancel: AtomicBool,
}

/// Downloads both databases. This is the only place where netglobe uses the network.
pub fn download(dir: &Path, progress: &Progress) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .user_agent(concat!("netglobe/", env!("CARGO_PKG_VERSION")))
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_global(Some(Duration::from_secs(3600)))
        .build()
        .into();
    let (year, month) = this_month();
    // The new release appears during the first days of a month.
    let candidates = [label(year, month), if month == 1 { label(year - 1, 12) } else { label(year, month - 1) }];
    // The small one first: without the big one nothing changes, so a failure leaves a consistent state.
    for name in [ASN, CITY] {
        fetch(&agent, dir, name, &candidates, progress)?;
    }
    Ok(())
}

fn fetch(agent: &ureq::Agent, dir: &Path, name: &str, months: &[String], progress: &Progress) -> Result<(), String> {
    for month in months {
        let target = file(dir, name, month);
        if target.exists() && open_file(&target).is_ok() {
            return Ok(());
        }
        let response = match agent.get(format!("https://download.db-ip.com/free/{name}-{month}.mmdb.gz")).call() {
            Ok(response) => response,
            Err(ureq::Error::StatusCode(404)) => continue,
            Err(e) => return Err(format!("Download failed: {e}")),
        };
        let body = response.into_body();
        progress.received.store(0, Relaxed);
        progress.total.store(body.content_length().unwrap_or(0), Relaxed);
        let part = dir.join(format!("{name}.part"));
        let result = unpack(body.into_reader(), &part, progress)
            .and_then(|()| open_file(&part).map(drop).map_err(|e| format!("The downloaded file is damaged: {e}")))
            .and_then(|()| fs::rename(&part, &target).map_err(|e| format!("Cannot save the database: {e}")));
        if result.is_err() {
            let _ = fs::remove_file(&part);
        }
        return result;
    }
    Err("DB-IP currently offers no database for this or the last month.".into())
}

fn unpack(source: impl Read, target: &Path, progress: &Progress) -> Result<(), String> {
    struct Counting<'a, R>(R, &'a Progress);
    impl<R: Read> Read for Counting<'_, R> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.1.cancel.load(Relaxed) {
                return Err(io::Error::other("cancelled"));
            }
            let n = self.0.read(buf)?;
            self.1.received.fetch_add(n as u64, Relaxed);
            Ok(n)
        }
    }
    let unpacked = || -> io::Result<()> {
        let mut out = io::BufWriter::with_capacity(1 << 20, File::create(target)?);
        io::copy(&mut flate2::read::GzDecoder::new(Counting(source, progress)), &mut out)?;
        out.flush()?;
        out.get_ref().sync_all()
    };
    unpacked().map_err(|e| format!("Download failed: {e}"))
}

pub fn current_month() -> String {
    let (year, month) = this_month();
    label(year, month)
}

fn label(year: i64, month: u32) -> String {
    format!("{year}-{month:02}")
}

fn this_month() -> (i64, u32) {
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    year_month(seconds as i64 / 86400)
}

/// Year and month of a day counted from 1970-01-01 (Howard Hinnant's civil_from_days).
fn year_month(days: i64) -> (i64, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let month = if shifted < 10 { shifted + 3 } else { shifted - 9 };
    (year_of_era + era * 400 + i64::from(month <= 2), month as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// MaxMind's public test database, installed like a downloaded one.
    fn test_db(name: &str) -> (PathBuf, GeoDb) {
        let dir = std::env::temp_dir().join(format!("netglobe-test-{}-{name}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::copy("tests/fixtures/City-Test.mmdb", file(&dir, CITY, "2026-11")).unwrap();
        fs::write(file(&dir, CITY, "2026-12"), b"damaged").unwrap();
        let db = GeoDb::open(&dir).unwrap();
        (dir, db)
    }

    #[test]
    fn finds_places() {
        let (dir, db) = test_db("places");
        assert_eq!(db.month, "2026-11", "skips the damaged newer file");
        let london = db.lookup("81.2.69.160".parse().unwrap()).place.unwrap();
        assert_eq!(london.name(), "London, United Kingdom");
        assert!((london.lat - 51.5).abs() < 0.1 && (london.lon + 0.1).abs() < 0.1);
        assert_eq!(db.lookup("::ffff:81.2.69.160".parse().unwrap()).place, Some(london.clone()));
        assert_eq!(db.lookup("64:ff9b::5102:45a0".parse().unwrap()).place, Some(london));
        let japan = db.lookup("2001:218::1".parse().unwrap()).place.unwrap();
        assert_eq!(japan.name(), "Japan");
        assert_eq!(db.lookup("127.0.0.1".parse().unwrap()), Geo::default());
        drop(db);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missing_database_is_no_error() {
        assert!(GeoDb::open(Path::new("/does/not/exist")).is_none());
    }

    #[test]
    fn unpacks_and_reports_damage() {
        let target = std::env::temp_dir().join(format!("netglobe-test-{}-unpack", std::process::id()));
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&[7; 100_000]).unwrap();
        let gz = gz.finish().unwrap();
        let progress = Progress::default();
        unpack(&gz[..], &target, &progress).unwrap();
        assert_eq!(fs::read(&target).unwrap(), vec![7; 100_000]);
        assert_eq!(progress.received.load(Relaxed), gz.len() as u64);
        assert!(unpack(&gz[..gz.len() - 9], &target, &progress).is_err(), "cut off");
        progress.cancel.store(true, Relaxed);
        assert!(unpack(&gz[..], &target, &progress).is_err(), "cancelled");
        fs::remove_file(target).unwrap();
    }

    #[test]
    fn months_from_days() {
        assert_eq!(year_month(0), (1970, 1));
        assert_eq!(year_month(11_016), (2000, 2)); // 2000-02-29
        assert_eq!(year_month(20_818), (2026, 12)); // 2026-12-31
        assert_eq!(year_month(20_819), (2027, 1));
    }
}
