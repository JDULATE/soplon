//! Taking a photo of the running system.
//!
//! The registry is read with the raw Win32 calls and every root is walked by
//! a pool of threads. Records are encoded as they are read and streamed to
//! the photo file, so memory stays small whatever the size of the system.

use crate::Error;
use crate::model::{Meta, Root, RootKind, under};
use crate::pool;
use crate::store::{Encoder, Sink, Writer};
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::time::Instant;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, HANDLE, SYSTEMTIME,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_ENUMERATE_SUB_KEYS, KEY_QUERY_VALUE,
    KEY_WOW64_64KEY, RegCloseKey, RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW, RegQueryInfoKeyW,
};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
const ACCESS: u32 = KEY_QUERY_VALUE | KEY_ENUMERATE_SUB_KEYS | KEY_WOW64_64KEY;

/// What a photo covers.
#[derive(Debug, Clone)]
pub struct Options {
    /// Registry keys, as "HKLM\..." or "HKCU\...".
    pub reg_roots: Vec<String>,
    pub file_roots: Vec<Root>,
    /// Keys and folders left out, with everything under them.
    pub exclude: Vec<String>,
}

impl Default for Options {
    fn default() -> Self {
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let windir = env("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        let mut roots = Vec::new();
        let mut add = |kind, path: Option<String>, shallow| {
            if let Some(path) = path {
                roots.push(Root {
                    kind,
                    path,
                    shallow,
                });
            }
        };
        add(RootKind::ProgramFiles, env("ProgramFiles"), false);
        add(RootKind::ProgramFilesX86, env("ProgramFiles(x86)"), false);
        add(RootKind::ProgramData, env("ProgramData"), false);
        add(RootKind::RoamingAppData, env("APPDATA"), false);
        add(RootKind::LocalAppData, env("LOCALAPPDATA"), false);
        add(
            RootKind::UserDesktop,
            env("USERPROFILE").map(|p| format!("{p}\\Desktop")),
            true,
        );
        add(
            RootKind::PublicDesktop,
            env("PUBLIC").map(|p| format!("{p}\\Desktop")),
            true,
        );
        add(
            RootKind::Tasks,
            Some(format!("{windir}\\System32\\Tasks")),
            false,
        );
        add(
            RootKind::Drivers,
            Some(format!("{windir}\\System32\\drivers")),
            false,
        );
        add(
            RootKind::System32,
            Some(format!("{windir}\\System32")),
            true,
        );
        add(
            RootKind::SysWow64,
            Some(format!("{windir}\\SysWOW64")),
            true,
        );

        let mut exclude = Vec::new();
        if let Some(local) = env("LOCALAPPDATA") {
            // Soplón's own photos, and the temp folder installers unpack to.
            exclude.push(format!("{local}\\soplon"));
            exclude.push(format!("{local}\\Temp"));
        }
        Options {
            reg_roots: vec![
                "HKLM\\SOFTWARE".into(),
                "HKLM\\SYSTEM\\CurrentControlSet\\Services".into(),
                "HKCU\\Software".into(),
            ],
            file_roots: roots,
            exclude,
        }
    }
}

/// Takes a photo and writes it to `path`. Places that cannot be read are left
/// out of it (and so out of any comparison) instead of failing the photo.
pub fn take(opts: &Options, path: &Path) -> Result<Meta, Error> {
    let start = Instant::now();
    let threads = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(2, 16);
    // Both walks are bound by the kernel; past ~8 threads the registry stops
    // scaling, so it gets two thirds and the folders the rest.
    let reg_threads = (threads * 2 / 3).max(1);
    let file_threads = (threads - reg_threads).max(1);
    let mut meta = Meta {
        taken: local_time(),
        admin: is_admin(),
        ..Meta::default()
    };

    let mut reg_seeds = Vec::new();
    for r in &opts.reg_roots {
        match open_path(r) {
            Some(h) => {
                reg_seeds.push(KeyTask {
                    handle: h as usize,
                    path: r.clone(),
                });
                meta.reg_roots.push(r.clone());
            }
            None => meta.unreadable += 1,
        }
    }
    let mut file_seeds = Vec::new();
    for r in &opts.file_roots {
        if std::fs::read_dir(&r.path).is_ok() {
            file_seeds.push(r.path.clone());
            meta.file_roots.push(r.clone());
        } else {
            meta.unreadable += 1;
        }
    }
    let shallow: Vec<&str> = opts
        .file_roots
        .iter()
        .filter(|r| r.shallow)
        .map(|r| r.path.as_str())
        .collect();
    // A shallow root does not list folders that are roots of their own
    // (System32 holds Tasks and drivers), so nothing is recorded twice.
    let roots: Vec<&str> = opts.file_roots.iter().map(|r| r.path.as_str()).collect();
    let exclude = &opts.exclude;

    let writer = Writer::create(path)?;
    let (reg, files) = std::thread::scope(|s| {
        let reg = s.spawn(|| {
            pool::run(
                reg_seeds,
                reg_threads,
                || RegAcc::new(writer.sink()),
                |task, q, acc| {
                    let h = task.handle as HKEY;
                    let mut path = task.path;
                    // SAFETY: the task owns `h`, an open key, closed right after.
                    unsafe {
                        walk_key(h, &mut path, acc, exclude, q);
                        RegCloseKey(h);
                    }
                },
            )
        });
        let files = s.spawn(|| {
            pool::run(
                file_seeds,
                file_threads,
                || FileAcc::new(writer.sink()),
                |dir, q, acc| walk_dir(dir, &shallow, &roots, exclude, acc, q),
            )
        });
        (
            reg.join().expect("registry walk"),
            files.join().expect("folder walk"),
        )
    });
    for mut a in reg {
        a.sink.send(a.enc.take());
        meta.keys += a.keys;
        meta.values += a.values;
        meta.unreadable += a.bad;
    }
    for mut a in files {
        a.sink.send(a.enc.take());
        meta.files += a.files;
        meta.unreadable += a.bad;
    }
    meta.millis = start.elapsed().as_millis() as u64;
    writer.finish(&meta)?;
    Ok(meta)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn excluded(path: &str, exclude: &[String]) -> bool {
    exclude.iter().any(|e| under(path, e))
}

/// Opens "HKLM\\..." or "HKCU\\..." for reading.
fn open_path(path: &str) -> Option<HKEY> {
    let (hive, sub) = path.split_once('\\').unwrap_or((path, ""));
    let hive: HKEY = match hive.to_ascii_uppercase().as_str() {
        "HKLM" => HKEY_LOCAL_MACHINE,
        "HKCU" => HKEY_CURRENT_USER,
        _ => return None,
    };
    let mut h: HKEY = std::ptr::null_mut();
    let sub = wide(sub);
    // SAFETY: valid predefined hive, null-terminated name, out pointer.
    let r = unsafe { RegOpenKeyExW(hive, sub.as_ptr(), 0, ACCESS, &mut h) };
    (r == ERROR_SUCCESS).then_some(h)
}

/// A key to walk, already open. Handles can be used from any thread.
struct KeyTask {
    handle: usize,
    path: String,
}

/// One registry thread: its encoder, its counts and its buffers.
struct RegAcc {
    enc: Encoder,
    sink: Sink,
    keys: u64,
    values: u64,
    bad: u64,
    name: Vec<u16>,
    data: Vec<u8>,
}

impl RegAcc {
    fn new(sink: Sink) -> Self {
        RegAcc {
            enc: Encoder::default(),
            sink,
            keys: 0,
            values: 0,
            bad: 0,
            // The longest value name the registry allows, plus the null.
            name: vec![0; 16_384],
            data: vec![0; 4 << 10],
        }
    }
}

/// Reads one key and, depth first, everything under it. When the shared
/// queue runs low, subkeys are handed (open) to idle threads instead.
///
/// # Safety
/// `h` must be an open registry key.
unsafe fn walk_key(
    h: HKEY,
    path: &mut String,
    acc: &mut RegAcc,
    exclude: &[String],
    q: &pool::Queue<KeyTask>,
) {
    // Sizing the buffers to this key matters: the registry API does work
    // in proportion to the buffer it is given, not to what it returns.
    let (mut max_sub, mut nvalues, mut max_name, mut max_data) = (0u32, 0u32, 0u32, 0u32);
    let null = std::ptr::null_mut();
    // SAFETY: out pointers to locals; the rest may be null.
    let r = unsafe {
        RegQueryInfoKeyW(
            h,
            null,
            null as _,
            null as _,
            null as _,
            &mut max_sub,
            null as _,
            &mut nvalues,
            &mut max_name,
            &mut max_data,
            null as _,
            null as _,
        )
    };
    if r != ERROR_SUCCESS {
        acc.bad += 1;
        return;
    }
    let name_len = (max_name.max(max_sub) as usize + 1).min(acc.name.len());
    let mut data_len = max_data as usize;
    if acc.data.len() < data_len {
        acc.data.resize(data_len, 0);
    }

    // A key and its values always go in the same batch.
    acc.sink.flush_if_full(&mut acc.enc);
    acc.enc.key(path);
    acc.keys += 1;
    let mut i = 0;
    while i < nvalues {
        let mut nlen = name_len as u32;
        let mut dlen = data_len as u32;
        let mut kind = 0u32;
        // SAFETY: buffers are at least as long as passed.
        let r = unsafe {
            RegEnumValueW(
                h,
                i,
                acc.name.as_mut_ptr(),
                &mut nlen,
                std::ptr::null(),
                &mut kind,
                acc.data.as_mut_ptr(),
                &mut dlen,
            )
        };
        if r == ERROR_MORE_DATA {
            // A value grew since the key was queried.
            data_len = (dlen as usize).max(data_len * 2).max(256);
            if acc.data.len() < data_len {
                acc.data.resize(data_len, 0);
            }
            continue;
        }
        i += 1;
        if r != ERROR_SUCCESS {
            if r != ERROR_NO_MORE_ITEMS {
                acc.bad += 1;
            }
            continue;
        }
        let name = String::from_utf16_lossy(&acc.name[..nlen as usize]);
        acc.enc.value(&name, kind, &acc.data[..dlen as usize]);
        acc.values += 1;
    }
    // Huge values are rare; do not keep their buffer for every later key.
    if acc.data.len() > 1 << 20 {
        acc.data = vec![0; 4 << 10];
    }

    let mut i = 0;
    loop {
        let mut nlen = name_len as u32;
        // SAFETY: buffer sized as passed.
        let r = unsafe {
            RegEnumKeyExW(
                h,
                i,
                acc.name.as_mut_ptr(),
                &mut nlen,
                std::ptr::null(),
                null,
                null as _,
                null as _,
            )
        };
        if r != ERROR_SUCCESS {
            break;
        }
        i += 1;
        let len = path.len();
        path.push('\\');
        path.push_str(&String::from_utf16_lossy(&acc.name[..nlen as usize]));
        if !excluded(path, exclude) {
            acc.name[nlen as usize] = 0;
            let mut c: HKEY = std::ptr::null_mut();
            // SAFETY: `h` is open, the name is null-terminated.
            if unsafe { RegOpenKeyExW(h, acc.name.as_ptr(), 0, ACCESS, &mut c) } == ERROR_SUCCESS {
                let task = KeyTask {
                    handle: c as usize,
                    path: path.clone(),
                };
                if let Err(task) = q.offer(task) {
                    drop(task);
                    // SAFETY: `c` was just opened and is closed below.
                    unsafe {
                        walk_key(c, path, acc, exclude, q);
                        RegCloseKey(c);
                    }
                }
            } else {
                acc.bad += 1;
            }
        }
        path.truncate(len);
    }
}

/// One folder thread.
struct FileAcc {
    enc: Encoder,
    sink: Sink,
    files: u64,
    bad: u64,
}

impl FileAcc {
    fn new(sink: Sink) -> Self {
        FileAcc {
            enc: Encoder::default(),
            sink,
            files: 0,
            bad: 0,
        }
    }
}

fn walk_dir(
    dir: String,
    shallow: &[&str],
    roots: &[&str],
    exclude: &[String],
    acc: &mut FileAcc,
    q: &pool::Queue<String>,
) {
    let mut stack = vec![dir];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            acc.bad += 1;
            continue;
        };
        acc.sink.flush_if_full(&mut acc.enc);
        acc.enc.dir(&dir);
        acc.files += 1;
        let descend = !shallow.iter().any(|s| s.eq_ignore_ascii_case(&dir));
        for e in rd.flatten() {
            let Ok(meta) = e.metadata() else {
                acc.bad += 1;
                continue;
            };
            let path = e.path();
            let Some(p) = path.to_str() else { continue };
            if excluded(p, exclude) || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                continue;
            }
            if meta.is_dir() {
                if descend {
                    if let Err(d) = q.offer(p.to_string()) {
                        stack.push(d);
                    }
                } else if !roots.iter().any(|r| r.eq_ignore_ascii_case(p)) {
                    acc.enc.dir(p);
                    acc.files += 1;
                }
            } else {
                acc.enc.file(p, meta.file_size(), meta.last_write_time());
                acc.files += 1;
            }
        }
    }
}

/// The local time, as "YYYY-MM-DD HH:MM:SS".
pub fn local_time() -> String {
    // SAFETY: SYSTEMTIME is plain data; all zeroes is valid.
    let mut t: SYSTEMTIME = unsafe { std::mem::zeroed() };
    // SAFETY: out pointer to a local.
    unsafe { GetLocalTime(&mut t) };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

/// Whether this process runs elevated.
pub fn is_admin() -> bool {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: pseudo handle of this process, out pointer to a local.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return false;
    }
    let mut e = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut len = 0u32;
    // SAFETY: buffer is a TOKEN_ELEVATION of the size passed.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            (&mut e as *mut TOKEN_ELEVATION).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
    };
    // SAFETY: token was opened above.
    unsafe { CloseHandle(token) };
    ok != 0 && e.TokenIsElevated != 0
}
