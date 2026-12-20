//! The same UTF-8 matcher is compiled into the search worker and the live
//! folder view. No worker round trip is needed to filter a cached directory.
use std::ffi::{c_int, c_void};
use std::ptr::NonNull;

#[derive(
    Default, Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(default, rename_all = "camelCase")]
pub struct Matching {
    pub fuzzy: bool,
    pub hide_noise: bool,
}

unsafe extern "C" {
    fn jffi_query_new(text: *const u8, len: usize, fuzzy: c_int) -> *mut c_void;
    fn jffi_query_free(q: *mut c_void);
    fn jffi_name_rank(q: *const c_void, name: *const u8, len: usize) -> c_int;
}

pub(super) struct Matcher(NonNull<c_void>);

impl Matcher {
    pub fn new(text: &str, fuzzy: bool) -> Self {
        // The native query copies the input and owns all storage until Drop.
        let ptr = unsafe { jffi_query_new(text.as_ptr(), text.len(), fuzzy.into()) };
        Self(NonNull::new(ptr).expect("Could not allocate filename matcher"))
    }

    pub fn matches(&self, name: &str) -> bool {
        // Both pointers remain valid for the duration of this read-only call.
        unsafe { jffi_name_rank(self.0.as_ptr(), name.as_ptr(), name.len()) >= 0 }
    }
}

impl Drop for Matcher {
    fn drop(&mut self) {
        unsafe { jffi_query_free(self.0.as_ptr()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_filenames_use_the_same_phrases_case_and_edits() {
        for (text, name, fuzzy, found) in [
            ("årsrapport", "A\u{30a}rsrapport.pdf", false, true),
            ("budget final", "Final Budget 2026.pdf", false, true),
            ("\"budget final\"", "Budget 2026 final.pdf", true, false),
            ("bugdet", "Budget 2026 final.pdf", true, true),
            ("bugdet", "Budget 2026 final.pdf", false, false),
            ("a*", "a.txt", false, false),
        ] {
            assert_eq!(Matcher::new(text, fuzzy).matches(name), found, "{text}");
        }
    }
}
