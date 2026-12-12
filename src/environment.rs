//! Windows-native, process-local environment overlay; never mutate the monitor.
use anyhow::{Context, Result, ensure};
use std::{cmp::Ordering, collections::BTreeMap};
use windows_sys::Win32::{
    Globalization::{CompareStringOrdinal, CSTR_LESS_THAN, CSTR_EQUAL, CSTR_GREATER_THAN},
    System::Environment::{GetEnvironmentStringsW, FreeEnvironmentStringsW},
};

fn compare(a: &[u16], b: &[u16]) -> Ordering {
    match unsafe { CompareStringOrdinal(a.as_ptr(), a.len() as i32, b.as_ptr(), b.len() as i32, 1) } {
        CSTR_LESS_THAN => Ordering::Less,
        CSTR_EQUAL => Ordering::Equal,
        CSTR_GREATER_THAN => Ordering::Greater,
        _ => a.cmp(b), // validated nonempty, representable names; defensive total order
    }
}
pub fn validate(env: &BTreeMap<String,String>) -> Result<()> {
    let mut names: Vec<Vec<u16>> = Vec::new();
    for (name, value) in env {
        ensure!(!name.trim().is_empty() && !name.contains(['=', '\0', '\r', '\n']), "invalid variable name");
        ensure!(!value.contains('\0'), "NUL in variable value");
        let name: Vec<_> = name.encode_utf16().collect();
        ensure!(name.len() <= 32767 && value.encode_utf16().count() <= 32767, "environment variable too long");
        ensure!(!names.iter().any(|old| compare(old, &name)==Ordering::Equal), "duplicate case-insensitive variable name");
        names.push(name);
    }
    Ok(())
}

struct Inherited(*mut u16);
impl Drop for Inherited {
    fn drop(&mut self) { unsafe { FreeEnvironmentStringsW(self.0); } }
}
pub fn block(env: &BTreeMap<String,String>) -> Result<Option<Vec<u16>>> {
    if env.is_empty() { return Ok(None); } // exact Windows inheritance when no overrides
    validate(env)?;
    let ptr = unsafe { GetEnvironmentStringsW() };
    ensure!(!ptr.is_null(), "GetEnvironmentStringsW failed");
    let inherited = Inherited(ptr);
    let mut rows: Vec<(Vec<u16>, Vec<u16>)> = Vec::new();
    // Windows owns a double-NUL-terminated block. Keep its drive-current-
    // directory entries (=C:=...) and raw UTF-16 values, including surrogates.
    let mut ptr = inherited.0;
    unsafe {
        while *ptr != 0 {
            let mut end = ptr;
            while *end != 0 { end = end.add(1); }
            let row = std::slice::from_raw_parts(ptr, end.offset_from(ptr) as usize);
            let split = row.iter().enumerate().skip(1).find(|(_, unit)| **unit == b'=' as u16)
                .map(|(i, _)| i).context("invalid inherited environment entry")?;
            rows.push((row[..split].to_vec(), row[split+1..].to_vec()));
            ptr = end.add(1);
        }
    }
    for (name, value) in env {
        let name: Vec<_> = name.encode_utf16().collect();
        rows.retain(|(old,_)| compare(old,&name)!=Ordering::Equal);
        rows.push((name, value.encode_utf16().collect()));
    }
    rows.sort_by(|(a,_),(b,_)| compare(a,b));
    let mut result = Vec::new();
    for (name,value) in rows {
        result.extend(name); result.push(b'=' as u16);
        result.extend(value); result.push(0);
    }
    if result.is_empty() { result.push(0); }
    result.push(0);
    Ok(Some(result))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overlays_without_mutating_parent_and_validates_names() {
        let original = std::env::var_os("PATH");
        let env = BTreeMap::from([("pAtH".into(),"unique-path".into()),("PM_TEST".into(),"雪".into())]);
        let raw = block(&env).unwrap().unwrap();
        let rows: Vec<_> = raw.split(|v| *v==0).filter(|r|!r.is_empty()).map(String::from_utf16_lossy).collect();
        assert_eq!(rows.iter().filter(|r| r.to_ascii_lowercase().starts_with("path=")).count(),1);
        assert!(rows.contains(&"pAtH=unique-path".into()));
        assert!(rows.contains(&"PM_TEST=雪".into()));
        assert_eq!(std::env::var_os("PATH"),original);
        assert!(validate(&BTreeMap::from([("PATH".into(),"a".into()),("path".into(),"b".into())])).is_err());
        assert!(validate(&BTreeMap::from([("=C:".into(),"a".into())])).is_err());
        assert!(block(&BTreeMap::new()).unwrap().is_none());
    }
}
