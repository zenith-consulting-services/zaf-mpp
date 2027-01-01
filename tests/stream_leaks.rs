//! Part of zaf-mpp. Licensed under the GNU Lesser General Public License,
//! version 2.1 or later.
//!
//! Counts the memory in use around the stream calls. Alone in its file, as
//! the allocator counts the whole process.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use zaf_mpp::ffi::{
    zaf_mpp_free_string, zaf_mpp_stream_close, zaf_mpp_stream_next, zaf_mpp_stream_open,
    ZAF_MPP_OMIT_EMPTY,
};

static IN_USE: AtomicUsize = AtomicUsize::new(0);

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        IN_USE.fetch_add(layout.size(), Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        IN_USE.fetch_sub(layout.size(), Ordering::Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Read up to `limit` texts and close the stream. Gives the memory that was
/// in use after each text, above what was in use before.
fn read(bytes: &[u8], flags: u32, limit: usize, in_use: &mut Vec<usize>) {
    in_use.clear();
    let before = IN_USE.load(Ordering::Relaxed);
    unsafe {
        let stream = zaf_mpp_stream_open(bytes.as_ptr(), bytes.len(), flags);
        for _ in 0..limit {
            let text = zaf_mpp_stream_next(stream);
            if text.is_null() {
                break;
            }
            zaf_mpp_free_string(text);
            in_use.push(IN_USE.load(Ordering::Relaxed) - before);
        }
        zaf_mpp_stream_close(stream);
    }
    assert_eq!(IN_USE.load(Ordering::Relaxed), before, "memory was leaked");
}

#[test]
fn streams_free_what_they_sent_and_leak_nothing() {
    let mut xer = String::from(
        "ERMHDR\t19\n%T\tPROJECT\n%F\tproj_id\texport_flag\n%R\t1\tY\n\
         %T\tTASK\n%F\ttask_id\tproj_id\ttask_name\n",
    );
    for i in 1..=10_000 {
        xer.push_str(&format!("%R\t{i}\t1\tActivity {i}\n"));
    }
    // Room for every text, so that this list takes no memory meanwhile.
    let mut in_use = Vec::with_capacity(1_000);
    for flags in [0, ZAF_MPP_OMIT_EMPTY, 99] {
        for limit in [0, 1, 2, usize::MAX] {
            read(xer.as_bytes(), flags, limit, &mut in_use);
        }
        read(b"no schedule", flags, usize::MAX, &mut in_use);
    }

    read(xer.as_bytes(), 0, usize::MAX, &mut in_use);
    assert!(in_use.len() > 5, "{in_use:?}");
    // The memory goes down on the way, not only at the end.
    let (first, last) = (in_use[0], in_use[in_use.len() - 1]);
    assert!(in_use[in_use.len() * 2 / 3] < first / 2, "{in_use:?}");
    assert!(last < first / 10, "{in_use:?}");
}
