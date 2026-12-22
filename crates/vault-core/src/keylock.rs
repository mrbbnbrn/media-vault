//! The master key's place in memory: a page of its own that Windows never
//! writes to its page file (nor Linux to swap). Wiped when it is dropped.
//! Should the system refuse to hold the page, it is ordinary memory as before.

use std::ffi::c_void;
use std::ops::Deref;

use zeroize::{Zeroize, Zeroizing};

use crate::crypto::{KEY_LEN, Key};

const PAGE: usize = 4096;

#[repr(C, align(4096))]
struct Page(Key);

pub struct LockedKey {
    page: Box<Page>,
    held: bool,
}

impl LockedKey {
    /// Takes the key over (the one given is wiped).
    pub fn new(key: Key) -> LockedKey {
        let mut page = Box::new(Page(Zeroizing::new([0u8; KEY_LEN])));
        // Held first, filled then.
        let held = hold(&page);
        page.0.copy_from_slice(&key[..]);
        LockedKey { page, held }
    }

    /// The system keeps it in memory.
    pub fn is_held(&self) -> bool {
        self.held
    }
}

impl Deref for LockedKey {
    type Target = Key;
    fn deref(&self) -> &Key {
        &self.page.0
    }
}

impl Drop for LockedKey {
    fn drop(&mut self) {
        self.page.0.zeroize();
        if self.held {
            let_go(&self.page);
        }
    }
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn VirtualLock(at: *const c_void, len: usize) -> i32;
    fn VirtualUnlock(at: *const c_void, len: usize) -> i32;
}

#[cfg(unix)]
unsafe extern "C" {
    fn mlock(at: *const c_void, len: usize) -> i32;
    fn munlock(at: *const c_void, len: usize) -> i32;
}

fn hold(page: &Page) -> bool {
    let at = (page as *const Page).cast::<c_void>();
    // SAFETY: `page` is exactly one whole page of ours, and nothing else is in it.
    #[cfg(windows)]
    return unsafe { VirtualLock(at, PAGE) != 0 };
    // SAFETY: as above.
    #[cfg(unix)]
    return unsafe { mlock(at, PAGE) == 0 };
}

fn let_go(page: &Page) {
    let at = (page as *const Page).cast::<c_void>();
    // SAFETY: the page `hold` was asked for, still ours.
    #[cfg(windows)]
    unsafe {
        VirtualUnlock(at, PAGE);
    }
    // SAFETY: as above.
    #[cfg(unix)]
    unsafe {
        munlock(at, PAGE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_key_has_a_page_of_its_own() {
        assert_eq!(std::mem::size_of::<Page>(), PAGE);
        let keys: Vec<LockedKey> = (0..4u8).map(|i| LockedKey::new(Zeroizing::new([i + 1; KEY_LEN]))).collect();
        assert!(keys.iter().all(|k| k.is_held()), "the system holds a few pages for anyone");
        for (i, k) in keys.iter().enumerate() {
            assert_eq!(k[..], [i as u8 + 1; KEY_LEN]);
            assert_eq!((&*k.page as *const Page as usize) % PAGE, 0);
        }
        // One that goes doesn't take the others with it.
        let mut keys = keys;
        drop(keys.remove(0));
        assert!(keys.iter().all(|k| k[0] > 1));
    }
}
