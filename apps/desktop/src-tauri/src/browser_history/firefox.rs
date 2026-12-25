//! Firefox history: profiles listed in `profiles.ini`, visits read from each
//! profile's `places.sqlite`.
//!
//! While Firefox runs, Places holds `places.sqlite` in WAL mode with an
//! exclusive lock, so a normal SQLite reader gets `SQLITE_BUSY`; and even when
//! Firefox is closed, opening a WAL database through SQLite may create `-wal`
//! and `-shm` files in Firefox's profile. So Memoprism never opens Firefox's files
//! with SQLite. It reads the bytes of `places.sqlite` and `places.sqlite-wal`
//! (plain reads are not blocked by SQLite's advisory locks), replays the WAL's
//! committed frames in memory exactly as SQLite's own WAL recovery would, and
//! queries the resulting image through an in-memory connection. Nothing is
//! written to disk, and the newest visits still in the WAL are included.
//!
//! Firefox, Firefox Developer Edition and Firefox Nightly share one
//! `profiles.ini`, so every profile found here is labelled "Firefox" whichever
//! edition uses it. profiles.ini cannot fully tell them apart: its
//! `[Install<hash>]` sections map an installation (the hash is of its
//! application folder path) only to that installation's *default* profile via
//! `Default=`, and other profiles carry no record of which edition last opened
//! them (only `compatibility.ini` inside the profile names the last
//! application folder, and it changes whenever another edition opens it).
//!
//! profiles.ini is treated as untrusted: each profile folder is resolved
//! through symlinks and accepted only inside the person's home folder and
//! outside macOS's privacy-protected folders, and relative profiles must stay
//! inside Firefox's data folder.

use std::{
    collections::HashSet,
    fs,
    io::{self, Read},
    ops::{Deref, DerefMut},
    path::{Component, Path},
    ptr::NonNull,
    thread,
    time::Duration,
};

use chrono::Utc;
use rusqlite::{types::ValueRef, Connection, Row};
use sha2::{Digest, Sha256};

use crate::{
    db::Database,
    error::{AppError, AppResult},
    exclusions::Exclusions,
    models::{ActivityEvent, ActivitySource, ChromeProfile, Settings},
    platform::{
        file_signature, fingerprint, nonempty, search_query_unless_excluded, Browser,
        MAX_HISTORY_SNAPSHOT_BYTES,
    },
};

/// `nsINavHistoryService` transitions that are pages the person navigated to:
/// LINK (1), TYPED (2), BOOKMARK (3), REDIRECT_PERMANENT (5) and
/// REDIRECT_TEMPORARY (6), whose visit is the redirect's target page. EMBED
/// (4), DOWNLOAD (7), FRAMED_LINK (8) and RELOAD (9) are left out, as
/// Firefox's own history views do.
const PAGE_VIEW_VISIT_TYPES: &str = "1,2,3,5,6";

/// How often a snapshot is retried when Firefox changes the files mid-read.
const SNAPSHOT_ATTEMPTS: usize = 3;

const SQLITE_HEADER_BYTES: usize = 100;
const WAL_HEADER_BYTES: usize = 32;
const WAL_FRAME_HEADER_BYTES: usize = 24;

/// Folders under the home folder that macOS guards with privacy (TCC)
/// prompts; a profile path pointing into them is never read.
const PROTECTED_HOME_FOLDERS: [&str; 5] = [
    "Library/Safari",
    "Library/Containers",
    "Library/Group Containers",
    "Library/Mail",
    "Library/Messages",
];

/// The browser's profiles, and whether its profile list was read reliably
/// (so stored profiles it no longer lists may be forgotten).
pub fn discover_profiles(
    browser: &Browser,
    root: &Path,
    settings: &Settings,
) -> (Vec<ChromeProfile>, bool) {
    match dirs::home_dir() {
        Some(home) => discover_profiles_in(browser, root, settings, &home),
        None => (Vec::new(), false),
    }
}

/// [`discover_profiles`] with the home folder given, so tests can use their
/// own.
///
/// Ids are `firefox:<folder>`, as before profiles were disambiguated. When two
/// profiles share a folder name, the first in profiles.ini keeps that id and
/// each later one gets `firefox:<folder>~<hash>`, the hash being of its
/// resolved path, so ids stay stable as long as the folders do not move.
fn discover_profiles_in(
    browser: &Browser,
    root: &Path,
    settings: &Settings,
    home: &Path,
) -> (Vec<ChromeProfile>, bool) {
    let Ok(ini) = fs::read_to_string(root.join("profiles.ini")) else {
        return (Vec::new(), false);
    };
    let (Ok(root), Ok(home)) = (root.canonicalize(), home.canonicalize()) else {
        return (Vec::new(), false);
    };
    let mut seen_paths = HashSet::new();
    let mut seen_ids = HashSet::new();
    let mut result = Vec::new();
    for section in profile_sections(&ini) {
        let Some(raw_path) = section.path else {
            continue;
        };
        let path = if section.is_relative {
            // profiles.ini is Firefox's file, not ours: a relative profile
            // path must stay inside Firefox's data folder.
            let relative = Path::new(raw_path);
            if raw_path.is_empty()
                || !relative
                    .components()
                    .all(|component| matches!(component, Component::Normal(_)))
            {
                continue;
            }
            root.join(relative)
        } else {
            let absolute = Path::new(raw_path);
            if !absolute.is_absolute()
                || absolute
                    .components()
                    .any(|component| matches!(component, Component::ParentDir))
            {
                continue;
            }
            absolute.to_path_buf()
        };
        // The id keeps the folder name as profiles.ini writes it, so a
        // symlinked profile keeps the id it had before paths were resolved.
        let Some(folder) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Ok(resolved) = path.canonicalize() else {
            continue;
        };
        if !readable_profile_folder(&resolved, &home)
            || (section.is_relative && !resolved.starts_with(&root))
            || !fs::symlink_metadata(resolved.join("places.sqlite"))
                .is_ok_and(|metadata| metadata.is_file())
            || !seen_paths.insert(resolved.clone())
        {
            continue;
        }
        let mut id = browser.profile_id(folder);
        if seen_ids.contains(&id) {
            let digest = Sha256::digest(resolved.as_os_str().as_encoded_bytes());
            let short: String = digest[..4].iter().map(|b| format!("{b:02x}")).collect();
            id = browser.profile_id(&format!("{folder}~{short}"));
        }
        if !seen_ids.insert(id.clone()) {
            continue;
        }
        result.push(ChromeProfile {
            selected: settings.selected_chrome_profiles.contains(&id),
            name: section
                .name
                .filter(|name| !name.trim().is_empty())
                .unwrap_or(folder)
                .to_string(),
            path: resolved.to_string_lossy().into_owned(),
            id,
            support_level: "history".into(),
            avatar_url: None,
            account: None,
            color: None,
            browser: browser.key.into(),
            browser_name: browser.app_name.into(),
            note: None,
        });
    }
    result.sort_by(|left, right| left.id.cmp(&right.id));
    (result, true)
}

/// Whether a resolved profile folder is one Memoprism may read: inside the home
/// folder and outside the privacy-protected folders.
fn readable_profile_folder(resolved: &Path, home: &Path) -> bool {
    resolved.starts_with(home)
        && resolved != home
        && !PROTECTED_HOME_FOLDERS
            .iter()
            .any(|folder| resolved.starts_with(home.join(folder)))
}

#[derive(Default)]
struct ProfileSection<'a> {
    name: Option<&'a str>,
    path: Option<&'a str>,
    is_relative: bool,
}

/// The `[ProfileN]` sections of profiles.ini. Like Firefox, a profile is
/// relative only with `IsRelative=1`.
fn profile_sections(ini: &str) -> Vec<ProfileSection<'_>> {
    let mut sections = Vec::new();
    let mut current: Option<ProfileSection> = None;
    for line in ini.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if let Some(header) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            sections.extend(current.take());
            let is_profile = header
                .strip_prefix("Profile")
                .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()));
            current = is_profile.then(ProfileSection::default);
            continue;
        }
        let (Some(section), Some((key, value))) = (current.as_mut(), line.split_once('=')) else {
            continue;
        };
        match key.trim() {
            "Name" => section.name = Some(value.trim()),
            "Path" => section.path = Some(value.trim()),
            "IsRelative" => section.is_relative = value.trim() == "1",
            _ => {}
        }
    }
    sections.extend(current);
    sections
}

/// Imports visits since `cutoff` (Unix seconds) from the profile folder.
pub fn import_history(
    db: &Database,
    exclusions: &Exclusions,
    app_name: &str,
    profile_id: &str,
    profile_path: &Path,
    cutoff: i64,
) -> AppResult<usize> {
    let source = profile_path.join("places.sqlite");
    if !source.is_file() || exclusions.excludes_app(app_name) {
        return Ok(0);
    }
    let connection = snapshot_places(&source)?;
    let mut statement = connection.prepare(&format!(
        "SELECT p.url,p.title,v.visit_date
             FROM moz_historyvisits v JOIN moz_places p ON p.id=v.place_id
             WHERE v.visit_date>=?1 AND v.visit_type IN ({PAGE_VIEW_VISIT_TYPES})
                AND p.url IS NOT NULL
             ORDER BY v.visit_date"
    ))?;
    let mut rows = statement.query([cutoff.saturating_mul(1_000_000)])?;
    let now = Utc::now().timestamp();
    let mut events = Vec::new();
    while let Some(row) = rows.next()? {
        let Some((url, title, visit_date)) = read_visit(row) else {
            continue;
        };
        let occurred_at = visit_date / 1_000_000;
        let event = ActivityEvent {
            id: None,
            occurred_at,
            ended_at: None,
            duration_seconds: 0,
            app_name: app_name.into(),
            window_title: None,
            search_query: search_query_unless_excluded(&url, exclusions),
            url: Some(url),
            page_title: title.and_then(nonempty),
            browser_profile_id: Some(profile_id.into()),
            source: ActivitySource::ChromeHistory,
            is_bootstrap: occurred_at < now.saturating_sub(30 * 86_400),
        };
        let event_fingerprint = fingerprint(&event);
        if let Some(event) = exclusions.apply(&event) {
            events.push((event, event_fingerprint));
        }
    }
    db.insert_events(&events)
}

/// A visit row's url, title and visit time, or `None` for a row that cannot
/// be read. Firefox stores truncated titles that may end in half a UTF-16
/// surrogate pair, which is not valid UTF-8, so text is read as bytes and
/// decoded lossily; a title of an unexpected type is dropped, a url or visit
/// time of one skips the row.
fn read_visit(row: &Row<'_>) -> Option<(String, Option<String>, i64)> {
    let text = |index: usize| match row.get_ref(index).ok()? {
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            Some(String::from_utf8_lossy(bytes).into_owned())
        }
        _ => None,
    };
    let url = text(0)?;
    let visit_date = row.get::<_, i64>(2).ok()?;
    Some((url, text(1), visit_date))
}

fn busy() -> AppError {
    AppError::InvalidInput("Firefox history is currently busy; import will retry.".into())
}

/// A permanent condition, unlike [`busy`]: retrying will not help.
fn too_large() -> AppError {
    AppError::InvalidInput(format!(
        "Firefox history is too large to import (over {} MB).",
        MAX_HISTORY_SNAPSHOT_BYTES / (1024 * 1024)
    ))
}

/// A consistent in-memory image of `places.sqlite` with its committed WAL
/// frames applied. Firefox may checkpoint or restart its WAL while the files
/// are read; the read is retried, then reported busy, whenever either file
/// changed underneath it, so a mix of old and new pages is never queried.
///
/// No `PRAGMA quick_check` is run on the image: the main file is accepted
/// only if its size and nanosecond modification time are the same before and
/// after the read (and no hot rollback journal exists), and WAL frames only
/// while their salts and running checksums hold, which is what SQLite itself
/// trusts on open. A file that is corrupt on disk makes the query fail with
/// `SQLITE_CORRUPT` instead; the image is read-only and in memory, so that
/// cannot harm anything, and checking every page on every import would cost
/// a full scan of the database each time.
fn snapshot_places(source: &Path) -> AppResult<Connection> {
    for attempt in 0..SNAPSHOT_ATTEMPTS {
        if attempt > 0 {
            thread::sleep(Duration::from_millis(100));
        }
        if let Some(image) = read_consistent_image(source)? {
            let mut connection = Connection::open_in_memory()?;
            // On failure SQLite frees the buffer itself (FREEONCLOSE).
            connection.deserialize(rusqlite::DatabaseName::Main, image.into_owned_data(), true)?;
            connection.pragma_update(None, "temp_store", "MEMORY")?;
            return Ok(connection);
        }
    }
    Err(busy())
}

/// A zero-filled buffer from `sqlite3_malloc64`, the allocator SQLite's
/// deserialize API takes ownership from; freed with `sqlite3_free` unless
/// handed to SQLite.
struct SqliteBuffer {
    pointer: NonNull<u8>,
    len: usize,
}

impl SqliteBuffer {
    fn zeroed(len: usize) -> AppResult<Self> {
        let size = u64::try_from(len).map_err(|_| too_large())?;
        // SAFETY: sqlite3_malloc64 returns null or `size` writable bytes.
        let pointer = NonNull::new(unsafe { rusqlite::ffi::sqlite3_malloc64(size) }.cast::<u8>())
            .ok_or_else(busy)?;
        // SAFETY: the allocation is `len` bytes; zeroing makes it initialized.
        unsafe { std::ptr::write_bytes(pointer.as_ptr(), 0, len) };
        Ok(Self { pointer, len })
    }

    fn into_owned_data(self) -> rusqlite::serialize::OwnedData {
        let (pointer, len) = (self.pointer, self.len);
        std::mem::forget(self);
        // SAFETY: allocated by sqlite3_malloc64, and no longer freed here.
        unsafe { rusqlite::serialize::OwnedData::from_raw_nonnull(pointer, len) }
    }
}

impl Deref for SqliteBuffer {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        // SAFETY: `len` initialized bytes owned by self.
        unsafe { std::slice::from_raw_parts(self.pointer.as_ptr(), self.len) }
    }
}

impl DerefMut for SqliteBuffer {
    fn deref_mut(&mut self) -> &mut [u8] {
        // SAFETY: `len` initialized bytes owned exclusively by self.
        unsafe { std::slice::from_raw_parts_mut(self.pointer.as_ptr(), self.len) }
    }
}

impl Drop for SqliteBuffer {
    fn drop(&mut self) {
        // SAFETY: allocated by sqlite3_malloc64 and not handed to SQLite.
        unsafe { rusqlite::ffi::sqlite3_free(self.pointer.as_ptr().cast()) };
    }
}

/// The database image, built in one SQLite allocation, or `None` when Firefox
/// changed or removed the files mid-read.
fn read_consistent_image(source: &Path) -> AppResult<Option<SqliteBuffer>> {
    let wal = source.with_file_name("places.sqlite-wal");
    let journal = source.with_file_name("places.sqlite-journal");
    let before = file_signature(source).ok_or_else(busy)?;
    let wal_before = file_signature(&wal);
    let wal_size = wal_before.map_or(0, |signature| signature.0);
    if before.0 < SQLITE_HEADER_BYTES as u64 {
        // Empty or shorter than SQLite's header: being created, or not a
        // database at all.
        return Err(busy());
    }
    if before.0.saturating_add(wal_size) > MAX_HISTORY_SNAPSHOT_BYTES {
        return Err(too_large());
    }
    // A hot rollback journal means an interrupted non-WAL write; the main
    // file alone is not a committed state then.
    if !journal_idle(&journal)? {
        return Err(busy());
    }
    let wal_bytes = match wal_before {
        Some(_) => match read_bounded(&wal)? {
            Some(bytes) => bytes,
            None => return Ok(None),
        },
        None => Vec::new(),
    };
    let commit = committed_wal(&wal_bytes);
    // The committed size from the WAL, or else the main file's.
    let image_len = match &commit {
        Some(WalCommit {
            pages: Some(pages),
            page_size,
            ..
        }) => pages
            .checked_mul(*page_size)
            .filter(|size| *size as u64 <= MAX_HISTORY_SNAPSHOT_BYTES)
            .ok_or_else(too_large)?,
        _ => usize::try_from(before.0).map_err(|_| too_large())?,
    };
    let mut image = SqliteBuffer::zeroed(image_len)?;
    let main_len = usize::try_from(before.0)
        .map_err(|_| too_large())?
        .min(image_len);
    if !read_prefix(source, &mut image[..main_len])? {
        return Ok(None);
    }
    if file_signature(source) != Some(before)
        || file_signature(&wal) != wal_before
        || wal_bytes.len() as u64 != wal_size
    {
        return Ok(None);
    }
    if !journal_idle(&journal)? {
        return Err(busy());
    }
    if let Some(commit) = commit {
        apply_wal(&mut image, &commit)?;
    }
    finish_image(&mut image)?;
    Ok(Some(image))
}

/// Fills `buffer` from the start of the file; `false` when the file vanished
/// or shrank while being read.
fn read_prefix(path: &Path, buffer: &mut [u8]) -> AppResult<bool> {
    let result = fs::File::open(path).and_then(|mut file| file.read_exact(buffer));
    match result {
        Ok(()) => Ok(true),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::UnexpectedEof
            ) =>
        {
            Ok(false)
        }
        Err(error) => Err(error.into()),
    }
}

/// The whole file, or `None` when it vanished (Firefox checkpoints and
/// deletes its WAL when it quits).
fn read_bounded(path: &Path) -> AppResult<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    let result = fs::File::open(path).and_then(|file| {
        file.take(MAX_HISTORY_SNAPSHOT_BYTES + 1)
            .read_to_end(&mut bytes)
    });
    match result {
        Ok(_) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn journal_idle(journal: &Path) -> AppResult<bool> {
    match fs::File::open(journal) {
        Ok(file) => {
            let mut header = Vec::new();
            file.take(8).read_to_end(&mut header)?;
            Ok(header.iter().all(|byte| *byte == 0))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(error.into()),
    }
}

/// The big-endian u32 at `offset`, or 0 past the end.
fn be_u32(bytes: &[u8], offset: usize) -> u32 {
    match bytes.get(offset..offset.saturating_add(4)) {
        Some(&[a, b, c, d]) => u32::from_be_bytes([a, b, c, d]),
        _ => 0,
    }
}

/// SQLite's WAL checksum: 32-bit words in the byte order the WAL's magic
/// number names, folded into a running pair.
fn wal_checksum(big_endian: bool, data: &[u8], (mut s0, mut s1): (u32, u32)) -> (u32, u32) {
    for pair in data.as_chunks::<8>().0 {
        let word = |at: usize| {
            let bytes = [pair[at], pair[at + 1], pair[at + 2], pair[at + 3]];
            if big_endian {
                u32::from_be_bytes(bytes)
            } else {
                u32::from_le_bytes(bytes)
            }
        };
        s0 = s0.wrapping_add(word(0)).wrapping_add(s1);
        s1 = s1.wrapping_add(word(4)).wrapping_add(s0);
    }
    (s0, s1)
}

/// A WAL's committed transactions.
struct WalCommit<'a> {
    page_size: usize,
    /// The database size in pages after the last commit, if any committed.
    pages: Option<usize>,
    /// Committed frames in order: page number and page contents.
    frames: Vec<(usize, &'a [u8])>,
}

/// Reads the WAL's committed transactions as SQLite's WAL recovery does:
/// frames count only while their salts match the header and the running
/// checksum holds, and only up to the last commit frame. Leftover frames from
/// before a WAL restart, a torn final write and an uncommitted transaction
/// are therefore ignored. `None` when the WAL is missing, truncated or has an
/// invalid header, which SQLite treats as an empty WAL.
fn committed_wal(wal: &[u8]) -> Option<WalCommit<'_>> {
    let header = wal.get(..WAL_HEADER_BYTES)?;
    let magic = be_u32(header, 0);
    if magic & 0xffff_fffe != 0x377f_0682 {
        return None;
    }
    let big_endian = magic & 1 == 1;
    let page_size = be_u32(header, 8) as usize;
    let header_checksum = wal_checksum(big_endian, &header[..24], (0, 0));
    if !page_size.is_power_of_two()
        || !(512..=65_536).contains(&page_size)
        || header_checksum != (be_u32(header, 24), be_u32(header, 28))
    {
        return None;
    }
    let salts = &header[16..24];
    let frame_size = WAL_FRAME_HEADER_BYTES + page_size;
    let mut checksum = header_checksum;
    let mut pending = Vec::new();
    let mut frames = Vec::new();
    let mut pages = None;
    for frame in wal[WAL_HEADER_BYTES..].chunks_exact(frame_size) {
        let (header, page) = frame.split_at(WAL_FRAME_HEADER_BYTES);
        if &header[8..16] != salts {
            break;
        }
        checksum = wal_checksum(big_endian, &header[..8], checksum);
        checksum = wal_checksum(big_endian, page, checksum);
        if checksum != (be_u32(header, 16), be_u32(header, 20)) {
            break;
        }
        let page_number = be_u32(header, 0) as usize;
        if page_number == 0 {
            break;
        }
        pending.push((page_number, page));
        let commit_pages = be_u32(header, 4) as usize;
        if commit_pages > 0 {
            frames.append(&mut pending);
            pages = Some(commit_pages);
        }
    }
    Some(WalCommit {
        page_size,
        pages,
        frames,
    })
}

/// Writes the committed WAL frames over the main-file image, which is already
/// sized to the committed database size; pages past it were truncated away
/// by a later commit.
fn apply_wal(image: &mut [u8], commit: &WalCommit<'_>) -> AppResult<()> {
    if commit.pages.is_none() {
        return Ok(());
    }
    if db_page_size(image) != Some(commit.page_size) {
        return Err(busy());
    }
    for (page_number, page) in &commit.frames {
        let Some(range) = page_number
            .checked_sub(1)
            .and_then(|index| index.checked_mul(commit.page_size))
            .and_then(|start| Some(start..start.checked_add(commit.page_size)?))
        else {
            continue;
        };
        if let Some(target) = image.get_mut(range) {
            target.copy_from_slice(page);
        }
    }
    Ok(())
}

/// The valid page size in a database header (1 means 65536).
fn db_page_size(image: &[u8]) -> Option<usize> {
    let raw = u16::from_be_bytes([*image.get(16)?, *image.get(17)?]) as usize;
    let size = if raw == 1 { 65_536 } else { raw };
    (size.is_power_of_two() && (512..=65_536).contains(&size)).then_some(size)
}

/// Checks the image is a whole SQLite header, then marks it as a
/// rollback-journal database so the in-memory connection reads it directly
/// instead of looking for a WAL.
fn finish_image(image: &mut [u8]) -> AppResult<()> {
    if image.len() < SQLITE_HEADER_BYTES
        || image.get(..16) != Some(b"SQLite format 3\0")
        || db_page_size(image).is_none()
    {
        return Err(busy());
    }
    let versions = image.get_mut(18..20).ok_or_else(busy)?;
    versions.copy_from_slice(&[1, 1]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::HistoryRequest;
    use crate::platform::BROWSERS;

    const VISIT_SECONDS: i64 = 1_700_000_000;

    fn firefox() -> &'static Browser {
        BROWSERS.iter().find(|b| b.key == "firefox").unwrap()
    }

    fn make_profile(root: &Path, relative: &str) -> std::path::PathBuf {
        let folder = root.join(relative);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("places.sqlite"), b"").unwrap();
        folder
    }

    fn create_places(folder: &Path) -> Connection {
        fs::create_dir_all(folder).unwrap();
        let connection = Connection::open(folder.join("places.sqlite")).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE moz_places(
                    id INTEGER PRIMARY KEY,
                    url LONGVARCHAR,
                    title LONGVARCHAR
                 );
                 CREATE TABLE moz_historyvisits(
                    id INTEGER PRIMARY KEY,
                    place_id INTEGER,
                    visit_date INTEGER,
                    visit_type INTEGER
                 );",
            )
            .unwrap();
        connection
    }

    fn add_visit(connection: &Connection, id: i64, url: &str, seconds: i64, visit_type: i64) {
        connection
            .execute(
                "INSERT INTO moz_places(id,url,title) VALUES(?1,?2,?3)",
                rusqlite::params![id, url, format!("Page {id}")],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO moz_historyvisits(place_id,visit_date,visit_type) VALUES(?1,?2,?3)",
                rusqlite::params![id, seconds * 1_000_000, visit_type],
            )
            .unwrap();
    }

    fn imported(db: &Database) -> Vec<ActivityEvent> {
        db.history(&HistoryRequest {
            start_at: 0,
            end_at: i64::MAX,
            search: None,
            source: Some(ActivitySource::ChromeHistory),
            limit: None,
            offset: None,
        })
        .unwrap()
    }

    fn urls(db: &Database) -> Vec<String> {
        let mut urls: Vec<String> = imported(db).into_iter().filter_map(|e| e.url).collect();
        urls.sort();
        urls
    }

    /// A fake home folder holding Firefox's data folder, for path checks.
    struct Home {
        dir: tempfile::TempDir,
    }

    impl Home {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            fs::create_dir_all(dir.path().join("firefox")).unwrap();
            Self { dir }
        }

        fn path(&self) -> &Path {
            self.dir.path()
        }

        fn root(&self) -> std::path::PathBuf {
            self.path().join("firefox")
        }

        fn discover(&self, ini: &str, settings: &Settings) -> (Vec<ChromeProfile>, bool) {
            fs::write(self.root().join("profiles.ini"), ini).unwrap();
            discover_profiles_in(firefox(), &self.root(), settings, self.path())
        }
    }

    fn resolved(path: &Path) -> String {
        path.canonicalize().unwrap().to_string_lossy().into_owned()
    }

    #[test]
    fn profiles_ini_lists_relative_and_absolute_profiles() {
        let home = Home::new();
        let root = home.root();
        let elsewhere = home.path().join("elsewhere");
        make_profile(&root, "Profiles/abcd1234.default-release");
        let absolute = make_profile(&elsewhere, "efgh5678.work");
        make_profile(&root, "Profiles/nohistory");
        fs::remove_file(root.join("Profiles/nohistory/places.sqlite")).unwrap();
        make_profile(&elsewhere, "escaped");
        let ini = format!(
            "[General]\nStartWithLastProfile=1\n\n\
             [Install4F96D1932A9F858E]\nDefault=Profiles/abcd1234.default-release\n\n\
             [Profile0]\nName=default-release\nIsRelative=1\nPath=Profiles/abcd1234.default-release\nDefault=1\n\n\
             [Profile1]\nName=Work\nIsRelative=0\nPath={}\n\n\
             [Profile2]\nName=Missing\nIsRelative=1\nPath=Profiles/nohistory\n\n\
             [Profile3]\nName=Escape\nIsRelative=1\nPath=../elsewhere/escaped\n\n\
             [Profile4]\nName=Relative as absolute\nIsRelative=0\nPath=Profiles/abcd1234.default-release\n\n\
             [Profile5]\nName=Duplicate\nIsRelative=1\nPath=Profiles/abcd1234.default-release\n",
            absolute.display(),
        );
        let settings = Settings {
            selected_chrome_profiles: vec!["firefox:efgh5678.work".into()],
            ..Settings::default()
        };

        let (profiles, read_list) = home.discover(&ini, &settings);

        assert!(read_list);
        let ids: Vec<&str> = profiles.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(
            ids,
            ["firefox:abcd1234.default-release", "firefox:efgh5678.work"]
        );
        assert_eq!(profiles[0].name, "default-release");
        assert_eq!(
            profiles[0].path,
            resolved(&root.join("Profiles/abcd1234.default-release"))
        );
        assert!(!profiles[0].selected);
        assert_eq!(profiles[1].name, "Work");
        assert_eq!(profiles[1].path, resolved(&absolute));
        assert!(profiles[1].selected);
        assert_eq!(profiles[1].support_level, "history");
        assert_eq!(profiles[1].browser, "firefox");
        assert_eq!(profiles[1].browser_name, "Firefox");
    }

    #[test]
    fn missing_profiles_ini_is_not_a_reliable_list() {
        let root = tempfile::tempdir().unwrap();
        make_profile(root.path(), "Profiles/abcd1234.default-release");
        let (profiles, read_list) = discover_profiles(firefox(), root.path(), &Settings::default());
        assert!(profiles.is_empty());
        assert!(!read_list);
    }

    #[test]
    fn profiles_sharing_a_folder_name_get_distinct_stable_ids() {
        let home = Home::new();
        let root = home.root();
        make_profile(&root, "Profiles/same.default");
        let first = make_profile(&home.path().join("a"), "same.default");
        let second = make_profile(&home.path().join("b"), "same.default");
        let ini = format!(
            "[Profile0]\nName=Main\nIsRelative=1\nPath=Profiles/same.default\n\n\
             [Profile1]\nName=A\nIsRelative=0\nPath={}\n\n\
             [Profile2]\nName=B\nIsRelative=0\nPath={}\n",
            first.display(),
            second.display(),
        );

        let (profiles, _) = home.discover(&ini, &Settings::default());
        let (again, _) = home.discover(&ini, &Settings::default());

        assert_eq!(profiles.len(), 3);
        let id_of = |name: &str| profiles.iter().find(|p| p.name == name).unwrap().id.clone();
        // The first keeps the id a single profile always had.
        assert_eq!(id_of("Main"), "firefox:same.default");
        let (a, b) = (id_of("A"), id_of("B"));
        assert!(a.starts_with("firefox:same.default~"), "{a}");
        assert!(b.starts_with("firefox:same.default~"), "{b}");
        assert_ne!(a, b);
        let ids = |list: &[ChromeProfile]| list.iter().map(|p| p.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&profiles), ids(&again));
    }

    #[test]
    fn profile_folders_outside_home_or_in_protected_folders_are_refused() {
        let home = Home::new();
        let root = home.root();
        let outside = tempfile::tempdir().unwrap();
        let outside_profile = make_profile(outside.path(), "outside.default");
        // A relative profile that is a symlink to a folder outside home.
        fs::create_dir_all(root.join("Profiles")).unwrap();
        std::os::unix::fs::symlink(&outside_profile, root.join("Profiles/link.default")).unwrap();
        // A relative profile symlinked out of Firefox's folder but inside home.
        let in_home = make_profile(home.path(), "Documents/home.default");
        std::os::unix::fs::symlink(&in_home, root.join("Profiles/home-link.default")).unwrap();
        let containers = make_profile(home.path(), "Library/Containers/x/profile.default");
        let safari = make_profile(home.path(), "Library/Safari/profile.default");
        // places.sqlite itself a symlink to a file elsewhere.
        let linked_file = make_profile(home.path(), "linked.default");
        fs::remove_file(linked_file.join("places.sqlite")).unwrap();
        std::os::unix::fs::symlink(
            outside_profile.join("places.sqlite"),
            linked_file.join("places.sqlite"),
        )
        .unwrap();
        fs::write(home.path().join("places.sqlite"), b"").unwrap();
        let ini = format!(
            "[Profile0]\nName=Link\nIsRelative=1\nPath=Profiles/link.default\n\n\
             [Profile1]\nName=Outside\nIsRelative=0\nPath={}\n\n\
             [Profile2]\nName=Containers\nIsRelative=0\nPath={}\n\n\
             [Profile3]\nName=Safari\nIsRelative=0\nPath={}\n\n\
             [Profile4]\nName=HomeLink\nIsRelative=1\nPath=Profiles/home-link.default\n\n\
             [Profile5]\nName=LinkedFile\nIsRelative=0\nPath={}\n\n\
             [Profile6]\nName=Home\nIsRelative=0\nPath={}\n",
            outside_profile.display(),
            containers.display(),
            safari.display(),
            linked_file.display(),
            home.path().display(),
        );

        let (profiles, read_list) = home.discover(&ini, &Settings::default());

        assert!(read_list);
        assert!(
            profiles.is_empty(),
            "{:?}",
            profiles.iter().map(|p| &p.name).collect::<Vec<_>>()
        );
    }

    #[test]
    fn imports_page_views_since_cutoff() {
        let profile = tempfile::tempdir().unwrap();
        let connection = create_places(profile.path());
        add_visit(&connection, 1, "https://example.com/link", VISIT_SECONDS, 1);
        add_visit(
            &connection,
            2,
            "https://example.com/typed",
            VISIT_SECONDS + 1,
            2,
        );
        add_visit(
            &connection,
            3,
            "https://example.com/redirected",
            VISIT_SECONDS + 2,
            5,
        );
        add_visit(
            &connection,
            4,
            "https://ads.example/embed",
            VISIT_SECONDS + 3,
            4,
        );
        add_visit(
            &connection,
            5,
            "https://example.com/file.zip",
            VISIT_SECONDS + 4,
            7,
        );
        add_visit(
            &connection,
            6,
            "https://example.com/frame",
            VISIT_SECONDS + 5,
            8,
        );
        add_visit(
            &connection,
            7,
            "https://example.com/reload",
            VISIT_SECONDS + 6,
            9,
        );
        add_visit(
            &connection,
            8,
            "https://example.com/old",
            VISIT_SECONDS - 10,
            1,
        );
        add_visit(
            &connection,
            9,
            "https://www.google.com/search?q=local+ai",
            VISIT_SECONDS + 7,
            2,
        );
        drop(connection);
        let db = Database::in_memory().unwrap();

        let count = import_history(
            &db,
            &Exclusions::default(),
            "Firefox",
            "firefox:abcd.default-release",
            profile.path(),
            VISIT_SECONDS,
        )
        .unwrap();

        assert_eq!(count, 4);
        assert_eq!(
            urls(&db),
            [
                "https://example.com/link",
                "https://example.com/redirected",
                "https://example.com/typed",
                "https://www.google.com/search?q=local+ai",
            ]
        );
        let events = imported(&db);
        let link = events
            .iter()
            .find(|e| e.url.as_deref() == Some("https://example.com/link"))
            .unwrap();
        assert_eq!(link.occurred_at, VISIT_SECONDS);
        assert_eq!(link.duration_seconds, 0);
        assert_eq!(link.ended_at, None);
        assert_eq!(link.app_name, "Firefox");
        assert_eq!(link.page_title.as_deref(), Some("Page 1"));
        assert_eq!(
            link.browser_profile_id.as_deref(),
            Some("firefox:abcd.default-release")
        );
        assert!(link.is_bootstrap);
        assert!(events
            .iter()
            .any(|e| e.search_query.as_deref() == Some("local ai")));

        // Re-importing the same visits adds nothing.
        let again = import_history(
            &db,
            &Exclusions::default(),
            "Firefox",
            "firefox:abcd.default-release",
            profile.path(),
            VISIT_SECONDS,
        )
        .unwrap();
        assert_eq!(again, 0);
    }

    #[test]
    fn exclusions_drop_the_app_and_excluded_sites() {
        let profile = tempfile::tempdir().unwrap();
        let connection = create_places(profile.path());
        add_visit(&connection, 1, "https://example.com/work", VISIT_SECONDS, 1);
        add_visit(
            &connection,
            2,
            "https://private.example/secret",
            VISIT_SECONDS + 1,
            1,
        );
        drop(connection);
        let db = Database::in_memory().unwrap();

        let app_excluded = Exclusions::new(&["Firefox".into()], &[], &[]);
        assert_eq!(
            import_history(
                &db,
                &app_excluded,
                "Firefox",
                "firefox:p",
                profile.path(),
                0
            )
            .unwrap(),
            0
        );
        assert!(imported(&db).is_empty());

        let site_excluded = Exclusions::new(&[], &["private.example".into()], &[]);
        import_history(
            &db,
            &site_excluded,
            "Firefox",
            "firefox:p",
            profile.path(),
            0,
        )
        .unwrap();
        assert_eq!(urls(&db), ["https://example.com/work"]);
    }

    #[test]
    fn missing_places_imports_nothing() {
        let profile = tempfile::tempdir().unwrap();
        let db = Database::in_memory().unwrap();
        assert_eq!(
            import_history(
                &db,
                &Exclusions::default(),
                "Firefox",
                "firefox:p",
                profile.path(),
                0
            )
            .unwrap(),
            0
        );
    }

    /// Simulates a running Firefox: WAL mode, exclusive lock held, and recent
    /// visits committed only to the WAL.
    fn locked_wal_places(profile: &Path) -> Connection {
        let connection = create_places(profile);
        connection
            .execute_batch(
                "PRAGMA journal_mode=WAL;
                 PRAGMA wal_autocheckpoint=0;
                 PRAGMA locking_mode=EXCLUSIVE;",
            )
            .unwrap();
        add_visit(
            &connection,
            1,
            "https://example.com/checkpointed",
            VISIT_SECONDS,
            1,
        );
        connection
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .unwrap();
        add_visit(
            &connection,
            2,
            "https://example.com/in-wal",
            VISIT_SECONDS + 1,
            1,
        );
        add_visit(
            &connection,
            3,
            "https://example.com/in-wal-too",
            VISIT_SECONDS + 2,
            2,
        );
        connection
    }

    #[test]
    fn reads_committed_wal_visits_while_firefox_holds_the_lock() {
        let profile = tempfile::tempdir().unwrap();
        let firefox = locked_wal_places(profile.path());
        let wal = profile.path().join("places.sqlite-wal");
        assert!(fs::metadata(&wal).unwrap().len() > 0);
        // A normal SQLite reader is shut out, as Firefox shuts Memoprism out.
        let reader = Connection::open_with_flags(
            profile.path().join("places.sqlite"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        reader.busy_timeout(Duration::ZERO).unwrap();
        assert!(reader
            .query_row("SELECT count(*) FROM moz_places", [], |r| r
                .get::<_, i64>(0))
            .is_err());
        drop(reader);
        let files_before: Vec<_> = fs::read_dir(profile.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        let main_before = fs::read(profile.path().join("places.sqlite")).unwrap();
        let wal_before = fs::read(&wal).unwrap();
        let db = Database::in_memory().unwrap();

        let count = import_history(
            &db,
            &Exclusions::default(),
            "Firefox",
            "firefox:p",
            profile.path(),
            0,
        )
        .unwrap();

        assert_eq!(count, 3);
        assert_eq!(
            urls(&db),
            [
                "https://example.com/checkpointed",
                "https://example.com/in-wal",
                "https://example.com/in-wal-too",
            ]
        );
        // Firefox's files are untouched and no files were added beside them.
        let files_after: Vec<_> = fs::read_dir(profile.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(files_before.len(), files_after.len());
        assert_eq!(
            fs::read(profile.path().join("places.sqlite")).unwrap(),
            main_before
        );
        assert_eq!(fs::read(&wal).unwrap(), wal_before);
        drop(firefox);
    }

    #[test]
    fn a_torn_or_uncommitted_wal_tail_is_ignored() {
        let profile = tempfile::tempdir().unwrap();
        let firefox = locked_wal_places(profile.path());
        let copy = tempfile::tempdir().unwrap();
        fs::copy(
            profile.path().join("places.sqlite"),
            copy.path().join("places.sqlite"),
        )
        .unwrap();
        let mut wal = fs::read(profile.path().join("places.sqlite-wal")).unwrap();
        drop(firefox);
        // Cut the last transaction's commit frame in half: its visit must be
        // dropped, earlier commits kept.
        let page_size = be_u32(&wal, 8) as usize;
        let frame = WAL_FRAME_HEADER_BYTES + page_size;
        let frames = (wal.len() - WAL_HEADER_BYTES) / frame;
        let last_commit_start = (0..frames)
            .map(|i| WAL_HEADER_BYTES + i * frame)
            .rfind(|start| be_u32(&wal, start + 4) > 0)
            .unwrap();
        wal.truncate(last_commit_start + frame / 2);
        fs::write(copy.path().join("places.sqlite-wal"), &wal).unwrap();
        let db = Database::in_memory().unwrap();

        import_history(
            &db,
            &Exclusions::default(),
            "Firefox",
            "firefox:p",
            copy.path(),
            0,
        )
        .unwrap();

        assert_eq!(
            urls(&db),
            [
                "https://example.com/checkpointed",
                "https://example.com/in-wal",
            ]
        );
    }

    #[test]
    fn a_wal_with_stale_salts_is_ignored() {
        let profile = tempfile::tempdir().unwrap();
        let firefox = locked_wal_places(profile.path());
        let copy = tempfile::tempdir().unwrap();
        fs::copy(
            profile.path().join("places.sqlite"),
            copy.path().join("places.sqlite"),
        )
        .unwrap();
        let mut wal = fs::read(profile.path().join("places.sqlite-wal")).unwrap();
        drop(firefox);
        // A new WAL generation (different salt) makes the old frames stale.
        wal[16] ^= 0xff;
        let big_endian = be_u32(&wal, 0) & 1 == 1;
        let (s0, s1) = wal_checksum(big_endian, &wal[..24], (0, 0));
        wal[24..28].copy_from_slice(&s0.to_be_bytes());
        wal[28..32].copy_from_slice(&s1.to_be_bytes());
        fs::write(copy.path().join("places.sqlite-wal"), &wal).unwrap();
        let db = Database::in_memory().unwrap();

        import_history(
            &db,
            &Exclusions::default(),
            "Firefox",
            "firefox:p",
            copy.path(),
            0,
        )
        .unwrap();

        assert_eq!(urls(&db), ["https://example.com/checkpointed"]);
    }

    #[test]
    fn a_hot_rollback_journal_reports_busy() {
        let profile = tempfile::tempdir().unwrap();
        let connection = create_places(profile.path());
        add_visit(&connection, 1, "https://example.com/a", VISIT_SECONDS, 1);
        drop(connection);
        fs::write(profile.path().join("places.sqlite-journal"), [0xd9u8; 16]).unwrap();
        let db = Database::in_memory().unwrap();

        let error = import_history(
            &db,
            &Exclusions::default(),
            "Firefox",
            "firefox:p",
            profile.path(),
            0,
        )
        .unwrap_err();

        assert!(error.to_string().contains("busy"));
        assert!(imported(&db).is_empty());
    }

    fn import_all(profile: &Path, db: &Database) -> AppResult<usize> {
        import_history(
            db,
            &Exclusions::default(),
            "Firefox",
            "firefox:p",
            profile,
            0,
        )
    }

    #[test]
    fn truncated_places_files_are_refused_without_panicking() {
        let real = tempfile::tempdir().unwrap();
        let connection = create_places(real.path());
        add_visit(&connection, 1, "https://example.com/a", VISIT_SECONDS, 1);
        drop(connection);
        let bytes = fs::read(real.path().join("places.sqlite")).unwrap();
        let profile = tempfile::tempdir().unwrap();
        let db = Database::in_memory().unwrap();

        for len in 0..SQLITE_HEADER_BYTES {
            fs::write(profile.path().join("places.sqlite"), &bytes[..len]).unwrap();
            assert!(import_all(profile.path(), &db).is_err(), "length {len}");
        }
        for len in 0..SQLITE_HEADER_BYTES {
            let mut image = bytes[..len].to_vec();
            assert!(finish_image(&mut image).is_err(), "length {len}");
        }
        assert!(imported(&db).is_empty());
    }

    #[test]
    fn malformed_wal_bytes_never_panic() {
        let profile = tempfile::tempdir().unwrap();
        let firefox = locked_wal_places(profile.path());
        let wal = fs::read(profile.path().join("places.sqlite-wal")).unwrap();
        drop(firefox);
        let main = fs::read(profile.path().join("places.sqlite")).unwrap();
        for len in (0..wal.len()).step_by(97) {
            if let Some(commit) = committed_wal(&wal[..len]) {
                let mut image = main.clone();
                let _ = apply_wal(&mut image, &commit);
                let mut short = main[..main.len().min(60)].to_vec();
                let _ = apply_wal(&mut short, &commit);
            }
        }
        assert_eq!(be_u32(&[1, 2, 3], 0), 0);
        assert_eq!(be_u32(&[], usize::MAX), 0);
    }

    #[test]
    fn invalid_utf8_titles_are_decoded_lossily_and_unreadable_rows_skipped() {
        let profile = tempfile::tempdir().unwrap();
        let connection = create_places(profile.path());
        add_visit(&connection, 1, "https://example.com/good", VISIT_SECONDS, 1);
        // A title truncated inside a surrogate pair, as Firefox can store it,
        // and a visit whose time is not a number.
        connection
            .execute_batch(&format!(
                "INSERT INTO moz_places(id,url,title)
                    VALUES(2,'https://example.com/odd',CAST(x'4869EDA080' AS TEXT));
                 INSERT INTO moz_historyvisits(place_id,visit_date,visit_type)
                    VALUES(2,{},1);
                 INSERT INTO moz_places(id,url,title)
                    VALUES(3,'https://example.com/bad-time','Bad time');
                 INSERT INTO moz_historyvisits(place_id,visit_date,visit_type)
                    VALUES(3,'not a time',1);",
                (VISIT_SECONDS + 1) * 1_000_000,
            ))
            .unwrap();
        drop(connection);
        let db = Database::in_memory().unwrap();

        assert_eq!(import_all(profile.path(), &db).unwrap(), 2);

        assert_eq!(
            urls(&db),
            ["https://example.com/good", "https://example.com/odd"]
        );
        let odd = imported(&db)
            .into_iter()
            .find(|e| e.url.as_deref() == Some("https://example.com/odd"))
            .unwrap();
        assert!(odd.page_title.unwrap().starts_with("Hi\u{FFFD}"));
    }

    #[test]
    fn oversized_history_is_reported_as_too_large() {
        let profile = tempfile::tempdir().unwrap();
        let file = fs::File::create(profile.path().join("places.sqlite")).unwrap();
        // Sparse: takes no disk space.
        file.set_len(MAX_HISTORY_SNAPSHOT_BYTES + 1).unwrap();
        drop(file);
        let db = Database::in_memory().unwrap();

        let error = import_all(profile.path(), &db).unwrap_err().to_string();

        assert!(error.contains("too large"), "{error}");
        assert!(!error.contains("busy"), "{error}");
    }

    #[test]
    fn a_file_vanishing_mid_read_counts_as_changed() {
        let folder = tempfile::tempdir().unwrap();
        let missing = folder.path().join("places.sqlite-wal");
        assert!(read_bounded(&missing).unwrap().is_none());
        assert!(!read_prefix(&missing, &mut [0; 8]).unwrap());
        fs::write(&missing, [1, 2, 3]).unwrap();
        // Shrank below what its size said.
        assert!(!read_prefix(&missing, &mut [0; 8]).unwrap());
    }
}
