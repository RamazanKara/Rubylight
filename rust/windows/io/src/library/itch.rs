//! itch.io desktop app (`%APPDATA%\itch\butler.db`) discovery on Windows.
//!
//! Loads Windows' built-in `%SystemRoot%\System32\winsqlite3.dll` dynamically via `libloading`
//! to keep the database strictly read-only with `trusted_schema = OFF`, bounded lock wait and
//! row length, and a 3-second progress handler. Reuses `butterpollo_session::library::itch_parse`.
use anyhow::{Context, Result, ensure};
use butterpollo_session::library::{
    Game,
    itch_parse::{ItchRow, MAX_ITCH_GAMES, build_itch_game, parse_timestamp_str},
    paths,
};
use libloading::Library;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::{Duration, Instant};

const SQLITE_OK: c_int = 0;
const SQLITE_ROW: c_int = 100;
const SQLITE_OPEN_READONLY: c_int = 0x0000_0001;
const SQLITE_OPEN_NO_MUTEX: c_int = 0x0000_8000;
const SQLITE_LIMIT_LENGTH: c_int = 0;
const SQLITE_INTEGER: c_int = 1;
const SQLITE_TEXT: c_int = 3;
const MAX_DB_BYTES: u64 = 256 * 1024 * 1024;
const PROGRESS_STEP_OPS: c_int = 50_000;
const QUERY_TIMEOUT: Duration = Duration::from_secs(3);

/// Build the full System32 path to `winsqlite3.dll` (never a bare filename).
fn winsqlite3_path() -> Result<PathBuf> {
    let root = std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("WINDIR"))
        .context("Windows directory unavailable")?;
    Ok(Path::new(&root).join(r"System32\winsqlite3.dll"))
}

/// Callback invoked by SQLite every `PROGRESS_STEP_OPS` VM instructions to abort slow queries.
unsafe extern "C" fn progress_deadline(ctx: *mut c_void) -> c_int {
    if ctx.is_null() {
        return 0;
    }
    // SAFETY: `ctx` points to a live `Instant` owned by `DbGuard` for the entire connection life.
    let deadline = unsafe { &*(ctx as *const Instant) };
    c_int::from(Instant::now() >= *deadline)
}

struct WinSqlite {
    _lib: Library,
    open_v2: unsafe extern "C" fn(*const c_char, *mut *mut c_void, c_int, *const c_char) -> c_int,
    close_v2: unsafe extern "C" fn(*mut c_void) -> c_int,
    exec: unsafe extern "C" fn(
        *mut c_void,
        *const c_char,
        Option<
            unsafe extern "C" fn(*mut c_void, c_int, *mut *mut c_char, *mut *mut c_char) -> c_int,
        >,
        *mut c_void,
        *mut *mut c_char,
    ) -> c_int,
    busy_timeout: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    limit: unsafe extern "C" fn(*mut c_void, c_int, c_int) -> c_int,
    progress_handler: unsafe extern "C" fn(
        *mut c_void,
        c_int,
        Option<unsafe extern "C" fn(*mut c_void) -> c_int>,
        *mut c_void,
    ),
    prepare_v2: unsafe extern "C" fn(
        *mut c_void,
        *const c_char,
        c_int,
        *mut *mut c_void,
        *mut *const c_char,
    ) -> c_int,
    step: unsafe extern "C" fn(*mut c_void) -> c_int,
    finalize: unsafe extern "C" fn(*mut c_void) -> c_int,
    column_type: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    column_int64: unsafe extern "C" fn(*mut c_void, c_int) -> i64,
    column_text: unsafe extern "C" fn(*mut c_void, c_int) -> *const c_char,
}

impl WinSqlite {
    fn load() -> Result<Self> {
        let dll = winsqlite3_path()?;
        // SAFETY: `dll` is the absolute `%SystemRoot%\System32\winsqlite3.dll` system library.
        let lib = unsafe { Library::new(&dll)? };
        // SAFETY: each symbol name matches the stable SQLite C ABI exported by `winsqlite3.dll`.
        unsafe {
            let open_v2 = *lib.get::<_>(b"sqlite3_open_v2\0")?;
            let close_v2 = *lib.get::<_>(b"sqlite3_close_v2\0")?;
            let exec = *lib.get::<_>(b"sqlite3_exec\0")?;
            let busy_timeout = *lib.get::<_>(b"sqlite3_busy_timeout\0")?;
            let limit = *lib.get::<_>(b"sqlite3_limit\0")?;
            let progress_handler = *lib.get::<_>(b"sqlite3_progress_handler\0")?;
            let prepare_v2 = *lib.get::<_>(b"sqlite3_prepare_v2\0")?;
            let step = *lib.get::<_>(b"sqlite3_step\0")?;
            let finalize = *lib.get::<_>(b"sqlite3_finalize\0")?;
            let column_type = *lib.get::<_>(b"sqlite3_column_type\0")?;
            let column_int64 = *lib.get::<_>(b"sqlite3_column_int64\0")?;
            let column_text = *lib.get::<_>(b"sqlite3_column_text\0")?;
            Ok(Self {
                _lib: lib,
                open_v2,
                close_v2,
                exec,
                busy_timeout,
                limit,
                progress_handler,
                prepare_v2,
                step,
                finalize,
                column_type,
                column_int64,
                column_text,
            })
        }
    }

    fn has_column(&self, db: *mut c_void, table: &str, col: &str) -> bool {
        let Ok(sql) = CString::new(format!("SELECT {col} FROM {table} LIMIT 0")) else {
            return false;
        };
        let mut stmt: *mut c_void = ptr::null_mut();
        // SAFETY: `db` is an open SQLite handle and `sql` is NUL-terminated.
        let rc = unsafe { (self.prepare_v2)(db, sql.as_ptr(), -1, &mut stmt, ptr::null_mut()) };
        if !stmt.is_null() {
            // SAFETY: `stmt` was initialized by `sqlite3_prepare_v2`.
            unsafe {
                (self.finalize)(stmt);
            }
        }
        rc == SQLITE_OK
    }

    fn col_text(&self, stmt: *mut c_void, index: c_int) -> String {
        // SAFETY: `stmt` is stepped at `SQLITE_ROW` and `index` is within query columns.
        unsafe {
            let ptr = (self.column_text)(stmt, index);
            if ptr.is_null() {
                String::new()
            } else {
                CStr::from_ptr(ptr).to_string_lossy().trim().to_owned()
            }
        }
    }
}

struct DbGuard<'a> {
    api: &'a WinSqlite,
    ptr: *mut c_void,
    /// Kept boxed and dropped AFTER `sqlite3_close_v2` finishes.
    _deadline: Option<Box<Instant>>,
}

impl Drop for DbGuard<'_> {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            // SAFETY: unregister progress callback before closing connection.
            unsafe {
                (self.api.progress_handler)(self.ptr, 0, None, ptr::null_mut());
                (self.api.close_v2)(self.ptr);
            }
        }
    }
}

struct StmtGuard<'a> {
    api: &'a WinSqlite,
    ptr: *mut c_void,
}

impl Drop for StmtGuard<'_> {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            // SAFETY: `self.ptr` is owned by this guard and finalized once.
            unsafe {
                (self.api.finalize)(self.ptr);
            }
        }
    }
}

fn find_itch_client() -> bool {
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    if local
        .as_ref()
        .is_some_and(|dir| dir.join("itch/itch.exe").is_file())
    {
        return true;
    }
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|dir| dir.join("itch.exe").is_file())
    })
}

fn read_db(file: &Path, has_client: bool) -> Result<(Vec<Game>, Option<String>)> {
    ensure!(
        paths::is_safe_abs_path(file),
        "Invalid itch.io library path"
    );
    let meta = std::fs::symlink_metadata(file)?;
    ensure!(
        meta.is_file() && !meta.file_type().is_symlink() && meta.len() <= MAX_DB_BYTES,
        "Invalid itch.io library"
    );
    let api = WinSqlite::load()?;
    let path_c = CString::new(file.to_string_lossy().as_bytes())?;
    let mut raw_db: *mut c_void = ptr::null_mut();
    // SAFETY: `path_c` is NUL-terminated; opens strictly read-only.
    let rc = unsafe {
        (api.open_v2)(
            path_c.as_ptr(),
            &mut raw_db,
            SQLITE_OPEN_READONLY | SQLITE_OPEN_NO_MUTEX,
            ptr::null(),
        )
    };
    let mut db = DbGuard {
        api: &api,
        ptr: raw_db,
        _deadline: None,
    };
    ensure!(
        rc == SQLITE_OK && !db.ptr.is_null(),
        "Could not open butler.db"
    );
    let mut deadline = Box::new(Instant::now() + QUERY_TIMEOUT);
    let deadline_ptr: *mut c_void = (&mut *deadline as *mut Instant).cast();
    let pragma = CString::new("PRAGMA trusted_schema = OFF;")?;
    // SAFETY: `db.ptr` is open and valid; `deadline` is stored inside `db` until after close.
    unsafe {
        (api.busy_timeout)(db.ptr, 100);
        (api.limit)(db.ptr, SQLITE_LIMIT_LENGTH, 16 * 1024 * 1024);
        let pragma_rc = (api.exec)(
            db.ptr,
            pragma.as_ptr(),
            None,
            ptr::null_mut(),
            ptr::null_mut(),
        );
        ensure!(pragma_rc == SQLITE_OK, "Could not disable trusted_schema");
        (api.progress_handler)(
            db.ptr,
            PROGRESS_STEP_OPS,
            Some(progress_deadline),
            deadline_ptr,
        );
    }
    db._deadline = Some(deadline);

    if !api.has_column(db.ptr, "caves", "id")
        || !api.has_column(db.ptr, "games", "id")
        || !api.has_column(db.ptr, "install_locations", "id")
    {
        return Ok((vec![], None));
    }
    let folder_col = if api.has_column(db.ptr, "caves", "install_folder_name") {
        "c.install_folder_name"
    } else if api.has_column(db.ptr, "caves", "install_folder") {
        "c.install_folder"
    } else {
        return Ok((vec![], None));
    };
    let opt = |table, col, expr| {
        if api.has_column(db.ptr, table, col) {
            expr
        } else {
            "NULL"
        }
    };
    let sql = CString::new(format!(
        "SELECT c.id, c.game_id, g.title, l.path, {folder_col}, {}, {}, {}, {}, {}, {}
         FROM caves c
         JOIN games g ON g.id = c.game_id
         JOIN install_locations l ON l.id = c.install_location_id
         LIMIT {}",
        opt("caves", "custom_install_folder", "c.custom_install_folder"),
        opt("caves", "verdict", "c.verdict"),
        opt("caves", "seconds_run", "c.seconds_run"),
        opt("caves", "last_touched_at", "c.last_touched_at"),
        opt("games", "still_cover_url", "g.still_cover_url"),
        opt("games", "cover_url", "g.cover_url"),
        MAX_ITCH_GAMES + 1
    ))?;
    let mut raw_stmt: *mut c_void = ptr::null_mut();
    // SAFETY: `db.ptr` is open and `sql` is NUL-terminated.
    let rc = unsafe { (api.prepare_v2)(db.ptr, sql.as_ptr(), -1, &mut raw_stmt, ptr::null_mut()) };
    let stmt = StmtGuard {
        api: &api,
        ptr: raw_stmt,
    };
    ensure!(
        rc == SQLITE_OK && !stmt.ptr.is_null(),
        "Invalid itch.io query"
    );

    let mut games = Vec::new();
    let mut truncated = None;
    loop {
        // SAFETY: `stmt.ptr` is valid and owned by this loop.
        let step_rc = unsafe { (api.step)(stmt.ptr) };
        if step_rc != SQLITE_ROW {
            break;
        }
        if games.len() >= MAX_ITCH_GAMES {
            truncated = Some(format!(
                "Only the first {MAX_ITCH_GAMES} games of {} were read",
                file.display()
            ));
            break;
        }
        let cave_id = api.col_text(stmt.ptr, 0);
        // SAFETY: column 1 is `c.game_id`.
        let game_id = unsafe { (api.column_int64)(stmt.ptr, 1) };
        let title = api.col_text(stmt.ptr, 2);
        let install_root = api.col_text(stmt.ptr, 3);
        let folder_name = api.col_text(stmt.ptr, 4);
        let custom_dir = api.col_text(stmt.ptr, 5);
        let verdict = api.col_text(stmt.ptr, 6);
        // SAFETY: column 7 is `seconds_run`.
        let seconds_run = unsafe {
            ((api.column_type)(stmt.ptr, 7) == SQLITE_INTEGER)
                .then(|| (api.column_int64)(stmt.ptr, 7))
        };
        // SAFETY: reading column 8 type/value at active `SQLITE_ROW`.
        let last_touched_at = unsafe {
            match (api.column_type)(stmt.ptr, 8) {
                SQLITE_INTEGER => {
                    let ts = (api.column_int64)(stmt.ptr, 8);
                    (ts > 0).then_some(ts as u64)
                }
                SQLITE_TEXT => parse_timestamp_str(&api.col_text(stmt.ptr, 8)),
                _ => None,
            }
        };
        let still_cover_url = api.col_text(stmt.ptr, 9);
        let cover_url = api.col_text(stmt.ptr, 10);
        if let Some(game) = build_itch_game(
            ItchRow {
                cave_id: &cave_id,
                game_id,
                title: &title,
                install_root: &install_root,
                folder_name: &folder_name,
                custom_dir: &custom_dir,
                verdict: &verdict,
                seconds_run,
                last_touched_at,
                still_cover_url: &still_cover_url,
                cover_url: &cover_url,
            },
            "",
            has_client,
        ) {
            games.push(game);
        }
    }
    Ok((games, truncated))
}

pub(super) fn discover(games: &mut Vec<Game>, errors: &mut Vec<String>) {
    let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) else {
        return;
    };
    let file = appdata.join("itch/butler.db");
    if !super::emulators::is_local_fixed_drive(&file) || !file.is_file() {
        return;
    }
    let has_client = find_itch_client();
    match read_db(&file, has_client) {
        Ok((found, warning)) => {
            games.extend(found.into_iter().filter_map(Game::installed_with_cover));
            if let Some(warning) = warning {
                errors.push(warning);
            }
        }
        Err(error) => errors.push(format!("Reading {}: {error:#}", file.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn winsqlite3_loads_from_system32_and_progress_callback_checks_deadline() {
        let path = winsqlite3_path().unwrap();
        let text = path.to_string_lossy().to_ascii_lowercase();
        assert!(text.ends_with(r"\system32\winsqlite3.dll"), "{text}");

        let future = Instant::now() + Duration::from_secs(60);
        let past = Instant::now() - Duration::from_secs(1);
        // SAFETY: both `Instant` values stay live on this stack frame.
        unsafe {
            assert_eq!(
                progress_deadline((&future as *const Instant).cast_mut().cast()),
                0
            );
            assert_eq!(
                progress_deadline((&past as *const Instant).cast_mut().cast()),
                1
            );
            assert_eq!(progress_deadline(ptr::null_mut()), 0);
        }
    }
}
