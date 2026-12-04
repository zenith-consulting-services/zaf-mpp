//! Whole-reader test for task bit flags read through zero-length duplicate
//! metadata slots.
//!
//! Where a task's FixedMeta and Fixed2Meta slots are preceded by empty
//! slots with the same data offsets, MS Project takes the task's bit flags
//! (milestone, manually scheduled) from the earliest of those slots, while
//! the task's data still comes from its own slot. No file in the MPXJ
//! corpus has that layout, so this test takes a real MPP14 file, rewrites
//! its task FixedMeta and Fixed2Meta streams in memory to insert two such
//! slots before one task, and runs the full reader on the result.
//!
//! Run `scripts/fetch-test-data.sh` first; the test skips cleanly if the
//! corpus has not been fetched.

use std::io::{Cursor, Read, Write};
use std::path::Path;

use zaf_mpp::model::{Project, Task, TaskMode};

const FIXTURE: &str = "mpp14task-from2013.mpp";
const TASK_DIR: &str = "/   114/TBkndTask";
const META_HEADER: usize = 16;
const FIXED_META_ITEM: usize = 47;

fn fixture_bytes() -> Option<Vec<u8>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/mpxj/junit/data")
        .join(FIXTURE);
    if path.exists() {
        Some(std::fs::read(path).expect("read fixture"))
    } else {
        eprintln!(
            "skipping: {} not found, run scripts/fetch-test-data.sh first",
            path.display()
        );
        None
    }
}

fn read_stream(file: &[u8], name: &str) -> Vec<u8> {
    let mut cf = cfb::CompoundFile::open(Cursor::new(file)).expect("open compound file");
    let mut out = Vec::new();
    cf.open_stream(format!("{TASK_DIR}/{name}"))
        .expect("open stream")
        .read_to_end(&mut out)
        .expect("read stream");
    out
}

/// A copy of `file` with the task FixedMeta and Fixed2Meta streams replaced.
fn with_task_meta(file: &[u8], meta: &[u8], meta2: &[u8]) -> Vec<u8> {
    let mut cf = cfb::CompoundFile::open(Cursor::new(file.to_vec())).expect("open compound file");
    for (name, bytes) in [("FixedMeta", meta), ("Fixed2Meta", meta2)] {
        let mut stream = cf
            .create_stream(format!("{TASK_DIR}/{name}"))
            .expect("replace stream");
        stream.write_all(bytes).expect("write stream");
    }
    cf.flush().expect("flush compound file");
    cf.into_inner().into_inner()
}

/// FixedMeta-style block: 16 byte header (item count at byte 8), then
/// fixed-size items.
struct MetaBlock {
    header: Vec<u8>,
    items: Vec<Vec<u8>>,
}

impl MetaBlock {
    fn parse(bytes: &[u8], item_size: usize) -> MetaBlock {
        assert_eq!((bytes.len() - META_HEADER) % item_size, 0);
        MetaBlock {
            header: bytes[..META_HEADER].to_vec(),
            items: bytes[META_HEADER..]
                .chunks_exact(item_size)
                .map(<[u8]>::to_vec)
                .collect(),
        }
    }

    fn to_bytes(&self) -> Vec<u8> {
        let mut out = self.header.clone();
        let count = self.items.len() as i32;
        out[8..12].copy_from_slice(&count.to_le_bytes());
        for item in &self.items {
            out.extend_from_slice(item);
        }
        out
    }
}

/// Where the milestone and manually scheduled bits sit, per MPXJ's
/// MPP14Reader task bit flag tables.
struct Bits {
    milestone_byte: usize,
    milestone_mask: u8,
    manual_byte: usize,
    manual_mask: u8,
}

fn bits(application_version: u32) -> Bits {
    if application_version <= 14 {
        Bits {
            milestone_byte: 8,
            milestone_mask: 0x20,
            manual_byte: 8,
            manual_mask: 0x08,
        }
    } else {
        Bits {
            milestone_byte: 10,
            milestone_mask: 0x02,
            manual_byte: 8,
            manual_mask: 0x80,
        }
    }
}

fn set(item: &mut [u8], byte: usize, mask: u8, on: bool) {
    if on {
        item[byte] |= mask;
    } else {
        item[byte] &= !mask;
    }
}

fn json(task: &Task) -> String {
    serde_json::to_string(task).expect("serialise task")
}

fn task_by_uid(project: &Project, unique_id: i32) -> &Task {
    project
        .tasks
        .iter()
        .find(|t| t.unique_id == unique_id)
        .expect("task present")
}

#[test]
fn task_flags_read_from_earliest_zero_length_duplicate_slot() {
    let Some(file) = fixture_bytes() else {
        return;
    };
    let original = zaf_mpp::read_project_bytes(&file).expect("read original");
    let bits = bits(original.properties.application_version.unwrap_or(14));

    let meta_bytes = read_stream(&file, "FixedMeta");
    let meta2_bytes = read_stream(&file, "Fixed2Meta");
    let meta = MetaBlock::parse(&meta_bytes, FIXED_META_ITEM);
    let item2_size = (meta2_bytes.len() - META_HEADER) / meta.items.len();
    let meta2 = MetaBlock::parse(&meta2_bytes, item2_size);
    assert_eq!(meta.items.len(), meta2.items.len());

    // Find the slot of an auto-scheduled, non-milestone task whose start,
    // finish or duration changes when its own slot is marked manual, by
    // setting both bits directly on each slot in turn. The reader's
    // output for that variant is the expected output for the task.
    let mut chosen = None;
    for slot in 3..meta.items.len() {
        let mut own = MetaBlock::parse(&meta_bytes, FIXED_META_ITEM);
        let mut own2 = MetaBlock::parse(&meta2_bytes, item2_size);
        set(
            &mut own.items[slot],
            bits.milestone_byte,
            bits.milestone_mask,
            true,
        );
        set(
            &mut own2.items[slot],
            bits.manual_byte,
            bits.manual_mask,
            true,
        );
        let Ok(flagged) =
            zaf_mpp::read_project_bytes(&with_task_meta(&file, &own.to_bytes(), &own2.to_bytes()))
        else {
            continue;
        };
        let changed: Vec<&Task> = flagged
            .tasks
            .iter()
            .filter(|t| json(t) != json(task_by_uid(&original, t.unique_id)))
            .collect();
        let [task] = changed[..] else {
            continue;
        };
        let before = task_by_uid(&original, task.unique_id);
        if before.milestone
            || before.task_mode != TaskMode::AutoScheduled
            || !task.milestone
            || task.task_mode != TaskMode::ManuallyScheduled
        {
            continue;
        }
        if (task.start, task.finish, task.duration)
            != (before.start, before.finish, before.duration)
        {
            chosen = Some((slot, task.clone()));
            break;
        }
    }
    let (slot, expected) = chosen.expect("a task whose dates change when marked manual");
    let before = task_by_uid(&original, expected.unique_id);

    // Insert two empty slots before `slot` in both blocks, each a copy of
    // the task's own entry (so the same data offset, hence zero length),
    // with the deleted bits clear. The first carries the milestone and
    // manual bits; the second and the task's own slot carry neither.
    let mut dup = MetaBlock::parse(&meta_bytes, FIXED_META_ITEM);
    let mut dup2 = MetaBlock::parse(&meta2_bytes, item2_size);
    for (block, byte, mask) in [
        (&mut dup, bits.milestone_byte, bits.milestone_mask),
        (&mut dup2, bits.manual_byte, bits.manual_mask),
    ] {
        let mut empty = block.items[slot].clone();
        empty[0] &= !0x06;
        set(&mut empty, byte, mask, false);
        let mut first = empty.clone();
        set(&mut first, byte, mask, true);
        assert_eq!(block.items[slot][byte] & mask, 0, "task slot starts clear");
        block.items.insert(slot, empty);
        block.items.insert(slot, first);
    }
    let modified =
        zaf_mpp::read_project_bytes(&with_task_meta(&file, &dup.to_bytes(), &dup2.to_bytes()))
            .expect("read modified");

    // The task's flags, and the start, finish and duration they select,
    // come from the earliest duplicate slot.
    let task = task_by_uid(&modified, expected.unique_id);
    assert!(task.milestone, "milestone from resolved slot");
    assert_eq!(task.task_mode, TaskMode::ManuallyScheduled);
    assert_eq!(task.start, expected.start);
    assert_eq!(task.finish, expected.finish);
    assert_eq!(task.duration, expected.duration);
    assert_ne!(
        (task.start, task.finish, task.duration),
        (before.start, before.finish, before.duration)
    );
    assert_eq!(json(task), json(&expected));

    // Every other task is unchanged.
    assert_eq!(modified.tasks.len(), original.tasks.len());
    for (after, before) in modified.tasks.iter().zip(&original.tasks) {
        assert_eq!(after.unique_id, before.unique_id);
        if after.unique_id != expected.unique_id {
            assert_eq!(json(after), json(before), "task {}", before.unique_id);
        }
    }
}
