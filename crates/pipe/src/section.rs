//! The shared memory behind a client's images. The first page holds one counter, written by the
//! client: how many replies with images it has copied out. The rest belongs to [`crate::ring`].

use std::sync::atomic::{AtomicU64, Ordering};

use proto::wire::Span;
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, INVALID_HANDLE_VALUE};
use windows::Win32::System::Memory::*;
use windows::core::PCWSTR;

use crate::win::{Owned, Security, random_token, wide};

const HEADER: u64 = 4096;
/// Address space only: pages are committed when an image first needs them.
pub const LEN: u64 = 64 << 20;
const PREFIX: &str = r"Local\iphone-mcp.images.";

pub struct Section {
    view: *mut u8,
    len: u64,
    committed: u64,
    _h: Owned,
}

// SAFETY: the view is plain memory; the ring and the counter decide who touches which bytes.
unsafe impl Send for Section {}

impl Section {
    /// Returns the name the client opens.
    pub fn create(security: &Security) -> Result<(Section, String), String> {
        let name = format!("{PREFIX}{}", random_token());
        let w = wide(&name);
        let sa = security.attributes();
        // SAFETY: strings and attributes outlive the call; the handle is owned at once.
        let h = unsafe {
            let h = CreateFileMappingW(INVALID_HANDLE_VALUE, Some(&sa), PAGE_READWRITE | SEC_RESERVE, (LEN >> 32) as u32, LEN as u32, PCWSTR(w.as_ptr()))
                .map_err(|e| format!("cannot create shared memory: {e}"))?;
            let taken = GetLastError() == ERROR_ALREADY_EXISTS;
            let h = Owned(h);
            if taken {
                return Err("the shared memory name is taken".into());
            }
            h
        };
        let mut s = Section::map(h, LEN)?;
        s.commit(HEADER)?;
        Ok((s, name))
    }

    pub fn open(name: &str, len: u64) -> Result<Section, String> {
        if !name.starts_with(PREFIX) || len <= HEADER || len > LEN {
            return Err("not our shared memory".into());
        }
        let w = wide(name);
        // SAFETY: the string outlives the call.
        let h = unsafe { OpenFileMappingW((FILE_MAP_READ | FILE_MAP_WRITE).0, false, PCWSTR(w.as_ptr())) }
            .map_err(|e| format!("cannot open shared memory: {e}"))?;
        Section::map(Owned(h), len)
    }

    fn map(h: Owned, len: u64) -> Result<Section, String> {
        // SAFETY: a mapping handle; unmapped on drop.
        let v = unsafe { MapViewOfFile(h.0, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, len as usize) };
        if v.Value.is_null() {
            return Err(format!("cannot map shared memory: {}", windows::core::Error::from_thread()));
        }
        Ok(Section { view: v.Value.cast(), len, committed: 0, _h: h })
    }

    fn commit(&mut self, upto: u64) -> Result<(), String> {
        if upto <= self.committed {
            return Ok(());
        }
        let upto = upto.next_multiple_of(1 << 20).min(self.len);
        // SAFETY: inside our own view; committing twice is harmless.
        let p = unsafe { VirtualAlloc(Some(self.view.cast()), upto as usize, MEM_COMMIT, PAGE_READWRITE) };
        if p.is_null() {
            return Err(format!("no memory for an image: {}", windows::core::Error::from_thread()));
        }
        self.committed = upto;
        Ok(())
    }

    /// Bytes the ring may use.
    pub fn capacity(&self) -> u64 {
        self.len - HEADER
    }

    /// Replies the client has copied out.
    pub fn counter(&self) -> &AtomicU64 {
        // SAFETY: the committed, page-aligned header; both sides use it only as this atomic.
        unsafe { AtomicU64::from_ptr(self.view.cast()) }
    }

    /// Copies `data` to a ring offset that holds no live span.
    pub fn write(&mut self, at: u64, data: &[u8]) -> Result<Span, String> {
        let offset = HEADER + at;
        let end = offset + data.len() as u64;
        if end > self.len {
            return Err("an image outside the shared memory".into());
        }
        self.commit(end)?;
        // SAFETY: in bounds and committed; the client reads it only after our message names it.
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), self.view.add(offset as usize), data.len()) };
        Ok(Span { offset, len: data.len() as u64 })
    }

    /// Copies a span out. The caller bumps [`Section::counter`] afterwards.
    pub fn read(&self, s: Span) -> Result<Vec<u8>, String> {
        let ok = s.offset >= HEADER && s.offset.checked_add(s.len).is_some_and(|e| e <= self.len);
        if !ok {
            return Err("an image outside the shared memory".into());
        }
        let mut v = Vec::with_capacity(s.len as usize);
        // SAFETY: in bounds; the observer committed and filled it before naming it, and won't
        // write there until the counter moves.
        unsafe {
            std::ptr::copy_nonoverlapping(self.view.add(s.offset as usize), v.as_mut_ptr(), s.len as usize);
            v.set_len(s.len as usize);
        }
        Ok(v)
    }

    pub fn copied_one(&self) {
        self.counter().fetch_add(1, Ordering::Release);
    }
}

impl Drop for Section {
    fn drop(&mut self) {
        // SAFETY: the view from `map`, unmapped once.
        let _ = unsafe { UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.view.cast() }) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_sides_see_the_same_bytes() {
        let (mut s, name) = Section::create(&Security::this_session().unwrap()).unwrap();
        let c = Section::open(&name, LEN).unwrap();
        let data: Vec<u8> = (0..300_000u32).map(|i| i as u8).collect();
        let far = s.capacity() - 300_000;
        for at in [0, 5 << 20, far] {
            let span = s.write(at, &data).unwrap();
            assert_eq!(c.read(span).unwrap(), data);
        }
        c.copied_one();
        assert_eq!(s.counter().load(Ordering::Acquire), 1);
        assert!(s.write(far + 1, &data).is_err());
        assert!(c.read(Span { offset: 0, len: 8 }).is_err());
        assert!(c.read(Span { offset: u64::MAX, len: 8 }).is_err());
        assert!(Section::open(r"Local\something.else", LEN).is_err());
    }
}
