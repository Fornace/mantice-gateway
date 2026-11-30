use crate::*;

pub const SQLITE_OK: c_int = 0;
pub const SQLITE_ROW: c_int = 100;
pub const SQLITE_DONE: c_int = 101;
#[repr(C)]
pub struct Sqlite3 {
    pub _private: [u8; 0],
}

#[repr(C)]
pub struct SqliteStmt {
    pub _private: [u8; 0],
}

#[cfg_attr(
    target_os = "linux",
    link(name = "libsqlite3.so.0", kind = "dylib", modifiers = "+verbatim")
)]
#[cfg_attr(not(target_os = "linux"), link(name = "sqlite3", kind = "dylib"))]
unsafe extern "C" {
    fn sqlite3_open(filename: *const c_char, db: *mut *mut Sqlite3) -> c_int;
    fn sqlite3_close(db: *mut Sqlite3) -> c_int;
    fn sqlite3_exec(
        db: *mut Sqlite3,
        sql: *const c_char,
        callback: *mut c_void,
        callback_arg: *mut c_void,
        error: *mut *mut c_char,
    ) -> c_int;
    fn sqlite3_free(ptr: *mut c_void);
    fn sqlite3_errmsg(db: *mut Sqlite3) -> *const c_char;
    fn sqlite3_prepare_v2(
        db: *mut Sqlite3,
        sql: *const c_char,
        bytes: c_int,
        stmt: *mut *mut SqliteStmt,
        tail: *mut *const c_char,
    ) -> c_int;
    fn sqlite3_step(stmt: *mut SqliteStmt) -> c_int;
    fn sqlite3_finalize(stmt: *mut SqliteStmt) -> c_int;
    fn sqlite3_bind_text(
        stmt: *mut SqliteStmt,
        index: c_int,
        value: *const c_char,
        bytes: c_int,
        destructor: Option<unsafe extern "C" fn(*mut c_void)>,
    ) -> c_int;
    fn sqlite3_bind_int64(stmt: *mut SqliteStmt, index: c_int, value: i64) -> c_int;
    fn sqlite3_bind_double(stmt: *mut SqliteStmt, index: c_int, value: f64) -> c_int;
    fn sqlite3_column_text(stmt: *mut SqliteStmt, column: c_int) -> *const u8;
    fn sqlite3_column_int64(stmt: *mut SqliteStmt, column: c_int) -> i64;
    fn sqlite3_column_double(stmt: *mut SqliteStmt, column: c_int) -> f64;
}

pub struct DbConnection {
    pub(crate) raw: *mut Sqlite3,
}

impl DbConnection {
    pub fn open(path: &str) -> Result<Self, String> {
        let path = CString::new(path).map_err(|_| "database path contains NUL".to_string())?;
        let mut raw = ptr::null_mut();
        let status = unsafe { sqlite3_open(path.as_ptr(), &mut raw) };
        if status != SQLITE_OK {
            let message = sqlite_error(raw);
            if !raw.is_null() {
                unsafe { sqlite3_close(raw) };
            }
            return Err(message);
        }
        let connection = Self { raw };
        connection.exec("PRAGMA busy_timeout=5000; PRAGMA synchronous=NORMAL;")?;
        Ok(connection)
    }

    pub fn exec(&self, sql: &str) -> Result<(), String> {
        let sql = CString::new(sql).map_err(|_| "SQL contains NUL".to_string())?;
        let mut error = ptr::null_mut();
        let status = unsafe {
            sqlite3_exec(
                self.raw,
                sql.as_ptr(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut error,
            )
        };
        if status != SQLITE_OK {
            let message = if error.is_null() {
                sqlite_error(self.raw)
            } else {
                let value = unsafe { CStr::from_ptr(error) }
                    .to_string_lossy()
                    .into_owned();
                unsafe { sqlite3_free(error.cast()) };
                value
            };
            return Err(message);
        }
        Ok(())
    }

    pub fn prepare(&self, sql: &str) -> Result<DbStatement, String> {
        let sql = CString::new(sql).map_err(|_| "SQL contains NUL".to_string())?;
        let mut raw = ptr::null_mut();
        let status =
            unsafe { sqlite3_prepare_v2(self.raw, sql.as_ptr(), -1, &mut raw, ptr::null_mut()) };
        if status != SQLITE_OK {
            return Err(sqlite_error(self.raw));
        }
        Ok(DbStatement {
            raw,
            database: self.raw,
            bound_strings: Vec::new(),
        })
    }
}

impl Drop for DbConnection {
    fn drop(&mut self) {
        unsafe { sqlite3_close(self.raw) };
    }
}

pub struct DbStatement {
    pub(crate) raw: *mut SqliteStmt,
    pub(crate) database: *mut Sqlite3,
    pub(crate) bound_strings: Vec<CString>,
}

impl DbStatement {
    pub fn bind_text(&mut self, index: c_int, value: &str) -> Result<(), String> {
        let value = CString::new(value).map_err(|_| "bound value contains NUL".to_string())?;
        if unsafe { sqlite3_bind_text(self.raw, index, value.as_ptr(), -1, None) } != SQLITE_OK {
            return Err(sqlite_error(self.database));
        }
        self.bound_strings.push(value);
        Ok(())
    }
    pub fn bind_i64(&mut self, index: c_int, value: i64) -> Result<(), String> {
        if unsafe { sqlite3_bind_int64(self.raw, index, value) } != SQLITE_OK {
            return Err(sqlite_error(self.database));
        }
        Ok(())
    }
    pub fn bind_f64(&mut self, index: c_int, value: f64) -> Result<(), String> {
        if unsafe { sqlite3_bind_double(self.raw, index, value) } != SQLITE_OK {
            return Err(sqlite_error(self.database));
        }
        Ok(())
    }
    pub fn step(&mut self) -> Result<c_int, String> {
        let status = unsafe { sqlite3_step(self.raw) };
        if status == SQLITE_ROW || status == SQLITE_DONE {
            Ok(status)
        } else {
            Err(sqlite_error(self.database))
        }
    }
    pub fn done(&mut self) -> Result<(), String> {
        if self.step()? == SQLITE_DONE {
            Ok(())
        } else {
            Err("statement returned rows".to_string())
        }
    }
    pub fn text(&self, column: c_int) -> String {
        let value = unsafe { sqlite3_column_text(self.raw, column) };
        if value.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(value.cast()) }
                .to_string_lossy()
                .into_owned()
        }
    }
    pub fn integer(&self, column: c_int) -> i64 {
        unsafe { sqlite3_column_int64(self.raw, column) }
    }
    pub fn double(&self, column: c_int) -> f64 {
        unsafe { sqlite3_column_double(self.raw, column) }
    }
}

impl Drop for DbStatement {
    fn drop(&mut self) {
        unsafe { sqlite3_finalize(self.raw) };
    }
}

pub fn sqlite_error(database: *mut Sqlite3) -> String {
    if database.is_null() {
        "sqlite error".to_string()
    } else {
        unsafe { CStr::from_ptr(sqlite3_errmsg(database)) }
            .to_string_lossy()
            .into_owned()
    }
}
