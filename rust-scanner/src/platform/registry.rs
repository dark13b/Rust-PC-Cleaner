//! Minimal, safe Windows Registry wrapper built directly on `windows-sys`.
//! Replaces the `winreg` crate (which pulled a duplicate `windows-sys 0.59` tree).

#![cfg(target_os = "windows")]

use std::fmt;
use std::io;
use std::ptr;

use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyW, RegDeleteTreeW, RegEnumKeyExW, RegEnumValueW,
    RegOpenKeyExW, RegQueryInfoKeyW, RegQueryValueExW, RegSetValueExW, REG_OPTION_NON_VOLATILE,
};
pub use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_ALL_ACCESS, KEY_READ, KEY_SET_VALUE,
    KEY_WRITE, REG_BINARY, REG_DWORD, REG_EXPAND_SZ, REG_MULTI_SZ, REG_QWORD, REG_SAM_FLAGS,
    REG_SZ, REG_VALUE_TYPE,
};

const MAX_REG_NAME_UTF16: usize = 32_768;
const MAX_MORE_DATA_RETRIES: usize = 16;

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn win32_err(code: u32) -> io::Error {
    io::Error::from_raw_os_error(code as i32)
}

fn decode_utf16le_bytes(bytes: &[u8]) -> String {
    let mut u16s: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    while u16s.last() == Some(&0) {
        u16s.pop();
    }
    String::from_utf16_lossy(&u16s)
}

/// Raw Windows registry value (type tag + raw bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegValue {
    pub bytes: Vec<u8>,
    pub vtype: REG_VALUE_TYPE,
}

impl fmt::Display for RegValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.vtype {
            REG_SZ | REG_EXPAND_SZ => f.write_str(&decode_utf16le_bytes(&self.bytes)),
            REG_MULTI_SZ => {
                let u16s: Vec<u16> = self
                    .bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .collect();
                let parts: Vec<String> = u16s
                    .split(|&u| u == 0)
                    .filter(|s| !s.is_empty())
                    .map(String::from_utf16_lossy)
                    .collect();
                f.write_str(&parts.join("\n"))
            }
            REG_DWORD if self.bytes.len() >= 4 => {
                let v = u32::from_le_bytes([
                    self.bytes[0],
                    self.bytes[1],
                    self.bytes[2],
                    self.bytes[3],
                ]);
                write!(f, "{}", v)
            }
            REG_QWORD if self.bytes.len() >= 8 => {
                let v = u64::from_le_bytes([
                    self.bytes[0],
                    self.bytes[1],
                    self.bytes[2],
                    self.bytes[3],
                    self.bytes[4],
                    self.bytes[5],
                    self.bytes[6],
                    self.bytes[7],
                ]);
                write!(f, "{}", v)
            }
            _ => f.write_str(&String::from_utf8_lossy(&self.bytes)),
        }
    }
}

/// Trait for typed decoding from a raw `RegValue`.
pub trait FromRegValue: Sized {
    fn from_reg_value(val: &RegValue) -> io::Result<Self>;
}

impl FromRegValue for String {
    fn from_reg_value(val: &RegValue) -> io::Result<Self> {
        match val.vtype {
            REG_SZ | REG_EXPAND_SZ => Ok(decode_utf16le_bytes(&val.bytes)),
            REG_MULTI_SZ => Ok(val.to_string()),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Expected string registry value, got type {}", val.vtype),
            )),
        }
    }
}

impl FromRegValue for u32 {
    fn from_reg_value(val: &RegValue) -> io::Result<Self> {
        if val.vtype == REG_DWORD && val.bytes.len() >= 4 {
            Ok(u32::from_le_bytes([
                val.bytes[0],
                val.bytes[1],
                val.bytes[2],
                val.bytes[3],
            ]))
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Expected REG_DWORD value, got type {}", val.vtype),
            ))
        }
    }
}

/// RAII handle to a Windows registry key.
pub struct RegKey {
    hkey: HKEY,
    owned: bool,
}

impl Drop for RegKey {
    fn drop(&mut self) {
        if self.owned && !self.hkey.is_null() {
            unsafe {
                RegCloseKey(self.hkey);
            }
        }
    }
}

impl RegKey {
    /// Wraps a predefined root hive (e.g. `HKEY_CURRENT_USER`, `HKEY_LOCAL_MACHINE`).
    /// Predefined handles are not closed on drop.
    pub fn predef(hkey: HKEY) -> Self {
        Self { hkey, owned: false }
    }

    /// Opens a subkey with `KEY_READ` access.
    pub fn open_subkey(&self, subkey: &str) -> io::Result<Self> {
        self.open_subkey_with_flags(subkey, KEY_READ)
    }

    /// Opens a subkey with explicit SAM access flags.
    pub fn open_subkey_with_flags(&self, subkey: &str, flags: REG_SAM_FLAGS) -> io::Result<Self> {
        let wide = to_wide_null(subkey);
        let mut out: HKEY = ptr::null_mut();
        let status = unsafe { RegOpenKeyExW(self.hkey, wide.as_ptr(), 0, flags, &mut out) };
        if status == ERROR_SUCCESS {
            Ok(Self {
                hkey: out,
                owned: true,
            })
        } else {
            Err(win32_err(status))
        }
    }

    /// Creates or opens a subkey with `KEY_ALL_ACCESS`.
    pub fn create_subkey(&self, subkey: &str) -> io::Result<(Self, u32)> {
        self.create_subkey_with_flags(subkey, KEY_ALL_ACCESS)
    }

    /// Creates or opens a subkey with explicit SAM access flags.
    pub fn create_subkey_with_flags(
        &self,
        subkey: &str,
        flags: REG_SAM_FLAGS,
    ) -> io::Result<(Self, u32)> {
        let wide = to_wide_null(subkey);
        let mut out: HKEY = ptr::null_mut();
        let mut disp: u32 = 0;
        let status = unsafe {
            RegCreateKeyExW(
                self.hkey,
                wide.as_ptr(),
                0,
                ptr::null(),
                REG_OPTION_NON_VOLATILE,
                flags,
                ptr::null(),
                &mut out,
                &mut disp,
            )
        };
        if status == ERROR_SUCCESS {
            Ok((
                Self {
                    hkey: out,
                    owned: true,
                },
                disp,
            ))
        } else {
            Err(win32_err(status))
        }
    }

    /// Reads a raw registry value by name (empty string `""` reads the default value).
    pub fn get_raw_value(&self, name: &str) -> io::Result<RegValue> {
        let wide = to_wide_null(name);
        let mut vtype: REG_VALUE_TYPE = 0;
        let mut len: u32 = 0;
        let status = unsafe {
            RegQueryValueExW(
                self.hkey,
                wide.as_ptr(),
                ptr::null_mut(),
                &mut vtype,
                ptr::null_mut(),
                &mut len,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(win32_err(status));
        }

        let mut buf = vec![0u8; len as usize];
        for _ in 0..MAX_MORE_DATA_RETRIES {
            let mut cur_len = buf.len() as u32;
            let status = unsafe {
                RegQueryValueExW(
                    self.hkey,
                    wide.as_ptr(),
                    ptr::null_mut(),
                    &mut vtype,
                    buf.as_mut_ptr(),
                    &mut cur_len,
                )
            };
            if status == ERROR_SUCCESS {
                buf.truncate(cur_len as usize);
                return Ok(RegValue { bytes: buf, vtype });
            } else if status == ERROR_MORE_DATA {
                let next_len = (cur_len as usize).max(buf.len().saturating_mul(2).max(256));
                buf.resize(next_len, 0);
            } else {
                return Err(win32_err(status));
            }
        }
        Err(win32_err(ERROR_MORE_DATA))
    }

    /// Reads and decodes a typed registry value (`String` or `u32`).
    pub fn get_value<T: FromRegValue>(&self, name: &str) -> io::Result<T> {
        let raw = self.get_raw_value(name)?;
        T::from_reg_value(&raw)
    }

    /// Writes a `REG_SZ` string value (empty string `""` sets the default value).
    pub fn set_value(&self, name: &str, value: &str) -> io::Result<()> {
        let wide_val = to_wide_null(value);
        let bytes: Vec<u8> = wide_val.iter().flat_map(|u| u.to_le_bytes()).collect();
        self.set_raw_value(
            name,
            &RegValue {
                bytes,
                vtype: REG_SZ,
            },
        )
    }

    /// Writes a raw registry value.
    pub fn set_raw_value(&self, name: &str, val: &RegValue) -> io::Result<()> {
        let wide_name = to_wide_null(name);
        let status = unsafe {
            RegSetValueExW(
                self.hkey,
                wide_name.as_ptr(),
                0,
                val.vtype,
                val.bytes.as_ptr(),
                val.bytes.len() as u32,
            )
        };
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(win32_err(status))
        }
    }

    /// Recursively deletes `subkey` and all of its descendant subkeys/values.
    /// Refuses empty `subkey` to prevent wiping the parent hive/key itself.
    pub fn delete_subkey_all(&self, subkey: &str) -> io::Result<()> {
        if subkey.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Refusing to recursively delete empty registry subkey",
            ));
        }
        let wide = to_wide_null(subkey);
        let status = unsafe { RegDeleteTreeW(self.hkey, wide.as_ptr()) };
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(win32_err(status))
        }
    }

    /// Removes one direct key. The kernel refuses the operation if the key has subkeys.
    pub fn delete_leaf_subkey(&self, subkey: &str) -> io::Result<()> {
        if subkey.is_empty() || subkey.contains(['\\', '\0']) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected a direct registry subkey",
            ));
        }
        let wide = to_wide_null(subkey);
        let status = unsafe { RegDeleteKeyW(self.hkey, wide.as_ptr()) };
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(win32_err(status))
        }
    }

    /// Captures the shape and last-write time of the key around a value inventory read.
    pub fn inventory_stamp(&self) -> io::Result<(u32, u32, u64)> {
        use windows_sys::Win32::Foundation::FILETIME;
        let mut subkeys = 0;
        let mut values = 0;
        let mut modified = FILETIME::default();
        let status = unsafe {
            RegQueryInfoKeyW(
                self.hkey,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut subkeys,
                ptr::null_mut(),
                ptr::null_mut(),
                &mut values,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut modified,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(win32_err(status));
        }
        let modified =
            (u64::from(modified.dwHighDateTime) << 32) | u64::from(modified.dwLowDateTime);
        Ok((subkeys, values, modified))
    }

    /// Enumerates direct child subkey names under this key.
    pub fn enum_keys(&self) -> std::vec::IntoIter<io::Result<String>> {
        let mut max_subkey_len: u32 = 256;
        unsafe {
            let mut queried: u32 = 0;
            if RegQueryInfoKeyW(
                self.hkey,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut queried,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            ) == ERROR_SUCCESS
            {
                max_subkey_len = queried.saturating_add(1).max(256);
            }
        }

        let mut results = Vec::new();
        let mut buf = vec![0u16; max_subkey_len as usize];
        let mut index: u32 = 0;
        let mut retries: usize = 0;
        loop {
            let mut name_len = buf.len() as u32;
            let status = unsafe {
                RegEnumKeyExW(
                    self.hkey,
                    index,
                    buf.as_mut_ptr(),
                    &mut name_len,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            if status == ERROR_SUCCESS {
                results.push(Ok(String::from_utf16_lossy(&buf[..name_len as usize])));
                index += 1;
                retries = 0;
            } else if status == ERROR_NO_MORE_ITEMS {
                break;
            } else if status == ERROR_MORE_DATA {
                retries += 1;
                if retries > MAX_MORE_DATA_RETRIES || buf.len() >= MAX_REG_NAME_UTF16 {
                    results.push(Err(win32_err(ERROR_MORE_DATA)));
                    break;
                }
                let next_len = buf.len().saturating_mul(2).min(MAX_REG_NAME_UTF16);
                buf.resize(next_len, 0);
            } else {
                results.push(Err(win32_err(status)));
                break;
            }
        }
        results.into_iter()
    }

    /// Enumerates all `(name, RegValue)` pairs under this key.
    pub fn enum_values(&self) -> std::vec::IntoIter<io::Result<(String, RegValue)>> {
        let mut max_name_len: u32 = 256;
        let mut max_data_len: u32 = 1024;
        unsafe {
            let mut q_name: u32 = 0;
            let mut q_data: u32 = 0;
            if RegQueryInfoKeyW(
                self.hkey,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut q_name,
                &mut q_data,
                ptr::null_mut(),
                ptr::null_mut(),
            ) == ERROR_SUCCESS
            {
                max_name_len = q_name.saturating_add(1).max(256);
                max_data_len = q_data.max(256);
            }
        }

        let mut results = Vec::new();
        let mut name_buf = vec![0u16; max_name_len as usize];
        let mut data_buf = vec![0u8; max_data_len as usize];
        let mut index: u32 = 0;
        let mut retries: usize = 0;
        loop {
            let mut name_len = name_buf.len() as u32;
            let mut data_len = data_buf.len() as u32;
            let mut vtype: REG_VALUE_TYPE = 0;
            let status = unsafe {
                RegEnumValueW(
                    self.hkey,
                    index,
                    name_buf.as_mut_ptr(),
                    &mut name_len,
                    ptr::null_mut(),
                    &mut vtype,
                    data_buf.as_mut_ptr(),
                    &mut data_len,
                )
            };
            if status == ERROR_SUCCESS {
                let name = match String::from_utf16(&name_buf[..name_len as usize]) {
                    Ok(name) => name,
                    Err(err) => {
                        results.push(Err(io::Error::new(io::ErrorKind::InvalidData, err)));
                        break;
                    }
                };
                let bytes = data_buf[..data_len as usize].to_vec();
                results.push(Ok((name, RegValue { bytes, vtype })));
                index += 1;
                retries = 0;
            } else if status == ERROR_NO_MORE_ITEMS {
                break;
            } else if status == ERROR_MORE_DATA {
                retries += 1;
                if retries > MAX_MORE_DATA_RETRIES {
                    results.push(Err(win32_err(ERROR_MORE_DATA)));
                    break;
                }
                let mut grew_name = false;
                if ((name_len as usize).saturating_add(1) >= name_buf.len()
                    || data_len as usize <= data_buf.len())
                    && name_buf.len() < MAX_REG_NAME_UTF16
                {
                    let next_name = name_buf.len().saturating_mul(2).min(MAX_REG_NAME_UTF16);
                    name_buf.resize(next_name, 0);
                    grew_name = true;
                }
                if data_len as usize > data_buf.len() {
                    data_buf.resize(data_len as usize, 0);
                } else if !grew_name {
                    results.push(Err(win32_err(ERROR_MORE_DATA)));
                    break;
                }
            } else {
                results.push(Err(win32_err(status)));
                break;
            }
        }
        results.into_iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct HkcuCleanupGuard(String);
    impl Drop for HkcuCleanupGuard {
        fn drop(&mut self) {
            let hkcu = RegKey::predef(HKEY_CURRENT_USER);
            let _ = hkcu.delete_subkey_all(&self.0);
        }
    }

    #[test]
    fn hkcu_roundtrip_read_write_enum_and_delete() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root_path = format!(
            r"Software\ATLAS_RegHelper_Test_{}_{}",
            std::process::id(),
            nanos
        );

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        assert_eq!(
            hkcu.delete_subkey_all("").unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        let _cleanup = HkcuCleanupGuard(root_path.clone());
        let (key, _) = hkcu.create_subkey(&root_path).expect("create test key");

        key.set_value("", "Default Label").expect("set default");
        key.set_value("DisplayName", "ATLAS Test App")
            .expect("set sz");
        key.set_raw_value(
            "EstimatedSize",
            &RegValue {
                bytes: 4096u32.to_le_bytes().to_vec(),
                vtype: REG_DWORD,
            },
        )
        .expect("set dword");
        key.set_raw_value(
            "Approved",
            &RegValue {
                bytes: vec![0x02, 0x00, 0x00, 0x00],
                vtype: REG_BINARY,
            },
        )
        .expect("set binary");

        let (child, _) = key.create_subkey("ChildOne").expect("create child");
        child.set_value("Key", "Val").expect("set child val");
        drop(child);
        drop(key);

        let reopened = hkcu
            .open_subkey_with_flags(&root_path, KEY_READ)
            .expect("reopen");
        assert_eq!(reopened.get_value::<String>("").unwrap(), "Default Label");
        assert_eq!(
            reopened.get_value::<String>("DisplayName").unwrap(),
            "ATLAS Test App"
        );
        assert_eq!(reopened.get_value::<u32>("EstimatedSize").unwrap(), 4096);
        assert_eq!(
            reopened.get_raw_value("Approved").unwrap().bytes,
            vec![0x02, 0x00, 0x00, 0x00]
        );

        let subkeys: Vec<String> = reopened.enum_keys().flatten().collect();
        assert_eq!(subkeys, vec!["ChildOne".to_string()]);

        let vals: Vec<(String, RegValue)> = reopened.enum_values().flatten().collect();
        assert_eq!(vals.len(), 4);
        assert!(vals
            .iter()
            .any(|(k, v)| k == "DisplayName" && v.to_string() == "ATLAS Test App"));

        drop(reopened);

        hkcu.delete_subkey_all(&root_path)
            .expect("delete test tree");
        let missing = hkcu.open_subkey(&root_path);
        assert!(missing.is_err());
        assert_eq!(missing.err().unwrap().kind(), io::ErrorKind::NotFound);

        // Deleting a non-existent key returns NotFound
        let second_del = hkcu.delete_subkey_all(&root_path);
        assert_eq!(second_del.unwrap_err().kind(), io::ErrorKind::NotFound);
    }
}
