//! The undo on the real system: registry through Win32, services through
//! the Service Control Manager, tasks through schtasks and firewall rules
//! through netsh (both official Windows tools).

use super::{KeyValues, System, Tree};
use crate::model::Value;
use std::io;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use windows_sys::Win32::Foundation::{
    ERROR_CHILD_MUST_BE_VOLATILE, ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS, WIN32_ERROR,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_CREATE_SUB_KEY, KEY_ENUMERATE_SUB_KEYS,
    KEY_QUERY_VALUE, KEY_SET_VALUE, KEY_WOW64_64KEY, REG_OPTION_NON_VOLATILE, REG_OPTION_VOLATILE,
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegEnumKeyExW, RegEnumValueW,
    RegOpenKeyExW, RegQueryInfoKeyW, RegQueryValueExW, RegSetValueExW,
};
use windows_sys::Win32::System::Services::{
    CloseServiceHandle, ControlService, CreateServiceW, DeleteService, OpenSCManagerW,
    OpenServiceW, QueryServiceStatus, SC_HANDLE, SC_MANAGER_ALL_ACCESS, SC_MANAGER_CONNECT,
    SERVICE_ALL_ACCESS, SERVICE_CONTROL_STOP, SERVICE_QUERY_STATUS, SERVICE_STATUS, SERVICE_STOP,
    SERVICE_STOPPED,
};

const DELETE: u32 = 0x0001_0000;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The running system.
pub struct WinSystem {
    admin: bool,
}

impl WinSystem {
    pub fn new() -> Self {
        WinSystem {
            admin: crate::collect::is_admin(),
        }
    }
}

impl Default for WinSystem {
    fn default() -> Self {
        Self::new()
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn err(code: WIN32_ERROR) -> io::Error {
    io::Error::from_raw_os_error(code as i32)
}

fn split(path: &str) -> io::Result<(HKEY, &str)> {
    let (hive, sub) = path.split_once('\\').unwrap_or((path, ""));
    let h = match hive.to_ascii_uppercase().as_str() {
        "HKLM" => HKEY_LOCAL_MACHINE,
        "HKCU" => HKEY_CURRENT_USER,
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("rama del registro desconocida: {path}"),
            ));
        }
    };
    Ok((h, sub))
}

/// An open key, closed on drop.
struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by us.
        unsafe { RegCloseKey(self.0) };
    }
}

fn open(path: &str, access: u32) -> io::Result<Option<Key>> {
    let (hive, sub) = split(path)?;
    let sub = wide(sub);
    let mut h: HKEY = std::ptr::null_mut();
    // SAFETY: valid hive, null-terminated name, out pointer.
    let r = unsafe { RegOpenKeyExW(hive, sub.as_ptr(), 0, access | KEY_WOW64_64KEY, &mut h) };
    match r {
        ERROR_SUCCESS => Ok(Some(Key(h))),
        ERROR_FILE_NOT_FOUND => Ok(None),
        e => Err(err(e)),
    }
}

fn create(path: &str) -> io::Result<Key> {
    let (hive, sub) = split(path)?;
    let sub = wide(sub);
    let open = |options: u32| {
        let mut h: HKEY = std::ptr::null_mut();
        // SAFETY: valid hive, null-terminated name, out pointer.
        let r = unsafe {
            RegCreateKeyExW(
                hive,
                sub.as_ptr(),
                0,
                std::ptr::null(),
                options,
                KEY_SET_VALUE | KEY_CREATE_SUB_KEY | KEY_WOW64_64KEY,
                std::ptr::null(),
                &mut h,
                std::ptr::null_mut(),
            )
        };
        (r, h)
    };
    let (mut r, mut h) = open(REG_OPTION_NON_VOLATILE);
    // Under a volatile key (one that lives only in memory until the next
    // restart, like the session caches) a new key must be volatile too, as
    // the original was.
    if r == ERROR_CHILD_MUST_BE_VOLATILE {
        (r, h) = open(REG_OPTION_VOLATILE);
    }
    if r == ERROR_SUCCESS {
        Ok(Key(h))
    } else {
        Err(err(r))
    }
}

/// Reads all values and subkey names of an open key.
fn read_key(k: &Key) -> io::Result<(KeyValues, Vec<String>)> {
    let (mut nsub, mut max_sub, mut nval, mut max_name, mut max_data) =
        (0u32, 0u32, 0u32, 0u32, 0u32);
    let null = std::ptr::null_mut();
    // SAFETY: out pointers to locals.
    let r = unsafe {
        RegQueryInfoKeyW(
            k.0,
            null,
            null as _,
            null as _,
            &mut nsub,
            &mut max_sub,
            null as _,
            &mut nval,
            &mut max_name,
            &mut max_data,
            null as _,
            null as _,
        )
    };
    if r != ERROR_SUCCESS {
        return Err(err(r));
    }
    let mut name = vec![0u16; max_name.max(max_sub) as usize + 2];
    let mut data = vec![0u8; max_data as usize + 2];
    let mut values = Vec::new();
    let mut i = 0;
    while i < nval {
        let mut nl = name.len() as u32;
        let mut dl = data.len() as u32;
        let mut kind = 0u32;
        // SAFETY: buffers as long as passed.
        let r = unsafe {
            RegEnumValueW(
                k.0,
                i,
                name.as_mut_ptr(),
                &mut nl,
                std::ptr::null(),
                &mut kind,
                data.as_mut_ptr(),
                &mut dl,
            )
        };
        if r == ERROR_MORE_DATA {
            data.resize((dl as usize).max(data.len() * 2), 0);
            name.resize(name.len() * 2, 0);
            continue;
        }
        i += 1;
        if r == ERROR_SUCCESS {
            values.push((
                String::from_utf16_lossy(&name[..nl as usize]),
                Value::new(kind, &data[..dl as usize]),
            ));
        }
    }
    let mut subs = Vec::new();
    for i in 0..nsub {
        let mut nl = name.len() as u32;
        // SAFETY: buffer as long as passed.
        let r = unsafe {
            RegEnumKeyExW(
                k.0,
                i,
                name.as_mut_ptr(),
                &mut nl,
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if r == ERROR_SUCCESS {
            subs.push(String::from_utf16_lossy(&name[..nl as usize]));
        }
    }
    Ok((values, subs))
}

fn tree_into(path: &str, out: &mut Tree) -> io::Result<()> {
    let Some(k) = open(path, KEY_QUERY_VALUE | KEY_ENUMERATE_SUB_KEYS)? else {
        return Ok(());
    };
    let (values, subs) = read_key(&k)?;
    drop(k);
    out.push((path.to_string(), values));
    for s in subs {
        tree_into(&format!("{path}\\{s}"), out)?;
    }
    Ok(())
}

/// A service manager or service handle, closed on drop.
struct Sc(SC_HANDLE);

impl Drop for Sc {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by us.
        unsafe { CloseServiceHandle(self.0) };
    }
}

fn scm(access: u32) -> io::Result<Sc> {
    // SAFETY: local machine, default database.
    let h = unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), access) };
    if h.is_null() {
        Err(io::Error::last_os_error())
    } else {
        Ok(Sc(h))
    }
}

fn service(m: &Sc, name: &str, access: u32) -> io::Result<Sc> {
    let n = wide(name);
    // SAFETY: open manager, null-terminated name.
    let h = unsafe { OpenServiceW(m.0, n.as_ptr(), access) };
    if h.is_null() {
        Err(io::Error::last_os_error())
    } else {
        Ok(Sc(h))
    }
}

fn run(cmd: &mut Command, what: &str) -> io::Result<()> {
    let out = cmd.creation_flags(CREATE_NO_WINDOW).output()?;
    if out.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{what} terminó con error ({})",
            out.status
        )))
    }
}

fn get<'a>(own: &'a [(String, Value)], name: &str) -> Option<&'a Value> {
    own.iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v)
}

impl System for WinSystem {
    fn admin(&self) -> bool {
        self.admin
    }

    fn value(&self, key: &str, name: &str) -> io::Result<Option<Value>> {
        let Some(k) = open(key, KEY_QUERY_VALUE)? else {
            return Ok(None);
        };
        let n = wide(name);
        let mut kind = 0u32;
        let mut len = 0u32;
        // SAFETY: size query with a null buffer.
        let r = unsafe {
            RegQueryValueExW(
                k.0,
                n.as_ptr(),
                std::ptr::null(),
                &mut kind,
                std::ptr::null_mut(),
                &mut len,
            )
        };
        if r == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if r != ERROR_SUCCESS {
            return Err(err(r));
        }
        loop {
            let mut data = vec![0u8; len as usize];
            // SAFETY: buffer as long as passed.
            let r = unsafe {
                RegQueryValueExW(
                    k.0,
                    n.as_ptr(),
                    std::ptr::null(),
                    &mut kind,
                    data.as_mut_ptr(),
                    &mut len,
                )
            };
            match r {
                ERROR_SUCCESS => return Ok(Some(Value::new(kind, &data[..len as usize]))),
                ERROR_MORE_DATA => continue,
                ERROR_FILE_NOT_FOUND => return Ok(None),
                e => return Err(err(e)),
            }
        }
    }

    fn values(&self, key: &str) -> io::Result<Option<KeyValues>> {
        match open(key, KEY_QUERY_VALUE | KEY_ENUMERATE_SUB_KEYS)? {
            Some(k) => Ok(Some(read_key(&k)?.0)),
            None => Ok(None),
        }
    }

    fn tree(&self, key: &str) -> io::Result<Tree> {
        let mut out = Vec::new();
        tree_into(key, &mut out)?;
        Ok(out)
    }

    fn set_value(&mut self, key: &str, name: &str, value: &Value) -> io::Result<()> {
        let k = create(key)?;
        let n = wide(name);
        // SAFETY: open key, null-terminated name, data of the length passed.
        let r = unsafe {
            RegSetValueExW(
                k.0,
                n.as_ptr(),
                0,
                value.kind,
                value.data.as_ptr(),
                value.data.len() as u32,
            )
        };
        if r == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(err(r))
        }
    }

    fn delete_value(&mut self, key: &str, name: &str) -> io::Result<()> {
        let Some(k) = open(key, KEY_SET_VALUE)? else {
            return Ok(());
        };
        let n = wide(name);
        // SAFETY: open key, null-terminated name.
        match unsafe { RegDeleteValueW(k.0, n.as_ptr()) } {
            ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
            e => Err(err(e)),
        }
    }

    fn create_key(&mut self, key: &str) -> io::Result<()> {
        create(key).map(|_| ())
    }

    fn delete_tree(&mut self, key: &str) -> io::Result<()> {
        let (hive, sub) = split(key)?;
        if sub.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "no se borra una rama entera del registro",
            ));
        }
        let s = wide(sub);
        // SAFETY: valid hive, null-terminated subkey (64-bit process: no redirection).
        match unsafe { RegDeleteTreeW(hive, s.as_ptr()) } {
            ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
            e => Err(err(e)),
        }
    }

    fn service_exists(&self, name: &str) -> bool {
        scm(SC_MANAGER_CONNECT)
            .and_then(|m| service(&m, name, SERVICE_QUERY_STATUS))
            .is_ok()
    }

    fn delete_service(&mut self, name: &str) -> io::Result<()> {
        let m = scm(SC_MANAGER_ALL_ACCESS)?;
        let s = service(&m, name, SERVICE_STOP | SERVICE_QUERY_STATUS | DELETE)?;
        // SAFETY: plain data, all zeroes is valid.
        let mut st: SERVICE_STATUS = unsafe { std::mem::zeroed() };
        // SAFETY: open service handle, out pointer. A stopped service fails; that is fine.
        unsafe { ControlService(s.0, SERVICE_CONTROL_STOP, &mut st) };
        for _ in 0..50 {
            // SAFETY: open service handle, out pointer.
            if unsafe { QueryServiceStatus(s.0, &mut st) } == 0
                || st.dwCurrentState == SERVICE_STOPPED
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        // SAFETY: open service handle with DELETE access.
        if unsafe { DeleteService(s.0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn create_service(&mut self, name: &str, own: &[(String, Value)]) -> io::Result<()> {
        let num = |n: &str, d: u64| get(own, n).and_then(Value::as_number).unwrap_or(d) as u32;
        let text = |n: &str| get(own, n).and_then(Value::as_text);
        let image = text("ImagePath")
            .ok_or_else(|| io::Error::other("el servicio guardado no tiene ImagePath"))?;
        let m = scm(SC_MANAGER_ALL_ACCESS)?;
        let n = wide(name);
        let display = text("DisplayName").map(|d| wide(&d));
        let img = wide(&image);
        // Only built-in accounts, which need no password.
        let account = text("ObjectName")
            .filter(|a| {
                a.eq_ignore_ascii_case("LocalSystem")
                    || a.to_ascii_uppercase().starts_with("NT AUTHORITY\\")
            })
            .map(|a| wide(&a));
        let ptr = |v: &Option<Vec<u16>>| v.as_ref().map_or(std::ptr::null(), |w| w.as_ptr());
        // SAFETY: open manager; all strings null-terminated or null.
        let h = unsafe {
            CreateServiceW(
                m.0,
                n.as_ptr(),
                ptr(&display),
                SERVICE_ALL_ACCESS,
                num("Type", 0x10),
                num("Start", 3),
                num("ErrorControl", 1),
                img.as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                ptr(&account),
                std::ptr::null(),
            )
        };
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        drop(Sc(h));
        Ok(())
    }

    fn task_exists(&self, task: &str) -> bool {
        Command::new("schtasks")
            .args(["/Query", "/TN", task])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .is_ok_and(|o| o.status.success())
    }

    fn delete_task(&mut self, task: &str) -> io::Result<()> {
        run(
            Command::new("schtasks").args(["/Delete", "/TN", task, "/F"]),
            "schtasks",
        )
    }

    fn create_task(&mut self, task: &str, xml: &Path) -> io::Result<()> {
        run(
            Command::new("schtasks")
                .args(["/Create", "/TN", task, "/XML"])
                .arg(xml)
                .arg("/F"),
            "schtasks",
        )
    }

    fn delete_firewall_rule(&mut self, name: &str) -> io::Result<()> {
        // netsh wants name="…" as one token; the plan refuses names with quotes.
        run(
            Command::new("netsh")
                .args(["advfirewall", "firewall", "delete", "rule"])
                .raw_arg(format!("name=\"{name}\"")),
            "netsh",
        )
    }
}
