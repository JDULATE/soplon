//! Taking a photo of the running system.
//!
//! The registry is read with the raw Win32 calls (one buffer per key, no
//! per-value allocation beyond what is kept) and every root is walked on its
//! own thread, so a full photo takes seconds rather than minutes.

use crate::model::{Entry, Root, RootKind, Snapshot, Sorted, Value, Values, under};
use crate::pool;
use std::os::windows::fs::MetadataExt;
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
            // SoplÃ³n's own photos, and the temp folder installers unpack to.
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

/// Takes a photo. Places that cannot be read are left out of it (and so out
/// of any comparison) instead of failing the whole photo.
pub fn take(opts: &Options) -> Snapshot {
    let start = Instant::now();
    let threads = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(2, 16);
    // Both walks are bound by the kernel; past ~8 threads the registry stops
    // scaling, so it gets two thirds and the folders the rest.
    let reg_threads = (threads * 2 / 3).max(1);
    let file_threads = (threads - reg_threads).max(1);
    let mut snap = Snapshot {
        taken: local_time(),
        admin: is_admin(),
        ..Snapshot::default()
    };

    let reg_seeds: Vec<KeyTask> = opts
        .reg_roots
        .iter()
        .filter_map(|r| {
            let h = open_path(r);
            if h.is_none() {
                snap.unreadable += 1;
            }
            h.map(|h| KeyTask {
                handle: h as usize,
                path: r.clone(),
            })
        })
        .collect();
    let file_seeds: Vec<String> = opts
        .file_roots
        .iter()
        .filter(|r| {
            let ok = std::fs::read_dir(&r.path).is_ok();
            if !ok {
                snap.unreadable += 1;
            }
            ok
        })
        .map(|r| r.path.clone())
        .collect();
    let shallow: Vec<&str> = opts
        .file_roots
        .iter()
        .filter(|r| r.shallow)
        .map(|r| r.path.as_str())
        .collect();
    let exclude = &opts.exclude;

    let (reg, files) = std::thread::scope(|s| {
        let reg = s.spawn(|| {
            pool::run(reg_seeds, reg_threads, |task, q, acc: &mut RegAcc| {
                let h = task.handle as HKEY;
                let mut path = task.path;
                // SAFETY: the task owns `h`, an open key, closed right after.
                unsafe {
                    walk_key(h, &mut path, acc, exclude, q);
                    RegCloseKey(h);
                }
            })
        });
        let files = s.spawn(|| {
            pool::run(
                file_seeds,
                file_threads,
                |dir, q, acc: &mut (Vec<(Box<str>, Entry)>, u64)| {
                    walk_dir(dir, &shallow, exclude, &mut acc.0, &mut acc.1, q);
                },
            )
        });
        (
            reg.join().expect("registry walk"),
            files.join().expect("folder walk"),
        )
    });

    let mut keys = Vec::with_capacity(reg.iter().map(|a| a.keys.len()).sum());
    for mut a in reg {
        keys.append(&mut a.keys);
        snap.unreadable += a.bad;
    }
    let mut entries = Vec::with_capacity(files.iter().map(|(f, _)| f.len()).sum());
    for (mut f, bad) in files {
        entries.append(&mut f);
        snap.unreadable += bad;
    }
    // A folder can be listed twice (System32 lists Tasks, which is a root
    // of its own); both copies are the same.
    let (reg, files) = std::thread::scope(|s| {
        let reg = s.spawn(|| Sorted::from_unique(keys));
        (reg.join().expect("sort"), Sorted::from_unique(entries))
    });
    snap.reg = reg;
    snap.files = files;
    snap.reg_roots = opts
        .reg_roots
        .iter()
        .filter(|r| snap.reg.contains_key(r))
        .cloned()
        .collect();
    snap.file_roots = opts
        .file_roots
        .iter()
        .filter(|r| snap.files.contains_key(&r.path))
        .cloned()
        .collect();
    snap.millis = start.elapsed().as_millis() as u64;
    snap
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn excluded(path: &str, exclude: &[String]) -> bool {
    exclude.iter().any(|e| under(path, e))
}

/// Opens "HKLM\..." or "HKCU\..." for reading.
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
    let r = unsafe {
        RegOpenKeyExW(
            hive,
            sub.as_ptr(),
            0,
            KEY_QUERY_VALUE | KEY_ENUMERATE_SUB_KEYS | KEY_WOW64_64KEY,
            &mut h,
        )
    };
    (r == ERROR_SUCCESS).then_some(h)
}

/// A key to walk, already open. Handles can be used from any thread.
struct KeyTask {
    handle: usize,
    path: String,
}

/// What one thread gathers from the registry.
struct RegAcc {
    keys: Vec<(Box<str>, Values)>,
    bad: u64,
    name: Vec<u16>,
    data: Vec<u8>,
}

impl Default for RegAcc {
    fn default() -> Self {
        RegAcc {
            keys: Vec::new(),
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
    let mut data_len = (max_data as usize).min(acc.data.len());

    let mut values = Vec::with_capacity(nvalues as usize);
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
            // A value grew since the key was queried, or is huge.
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
        values.push((
            name.into_boxed_str(),
            Value::new(kind, &acc.data[..dlen as usize]),
        ));
    }
    acc.keys
        .push((path.as_str().into(), Sorted::from_unsorted(values)));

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
            if unsafe {
                RegOpenKeyExW(
                    h,
                    acc.name.as_ptr(),
                    0,
                    KEY_QUERY_VALUE | KEY_ENUMERATE_SUB_KEYS | KEY_WOW64_64KEY,
                    &mut c,
                )
            } == ERROR_SUCCESS
            {
                let task = KeyTask {
                    handle: c as usize,
                    path: path.clone(),
                };
                if let Err(task) = q.offer(task) {
                    // SAFETY: `c` was just opened and is closed below.
                    unsafe {
                        walk_key(c, path, acc, exclude, q);
                        RegCloseKey(c);
                    }
                    drop(task);
                }
            } else {
                acc.bad += 1;
            }
        }
        path.truncate(len);
    }
}

fn walk_dir(
    dir: String,
    shallow: &[&str],
    exclude: &[String],
    out: &mut Vec<(Box<str>, Entry)>,
    bad: &mut u64,
    q: &pool::Queue<String>,
) {
    let mut stack = vec![dir];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            *bad += 1;
            continue;
        };
        out.push((dir.as_str().into(), Entry::Dir));
        let descend = !shallow.iter().any(|s| s.eq_ignore_ascii_case(&dir));
        for e in rd.flatten() {
            let Ok(meta) = e.metadata() else {
                *bad += 1;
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
                } else {
                    out.push((p.into(), Entry::Dir));
                }
            } else {
                out.push((
                    p.into(),
                    Entry::File {
                        size: meta.file_size(),
                        modified: meta.last_write_time(),
                    },
                ));
            }
        }
    }
}

fn local_time() -> String {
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
