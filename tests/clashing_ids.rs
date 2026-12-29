//! Part of zaf-mpp. Licensed under the GNU Lesser General Public License,
//! version 2.1 or later.
//!
//! P6 activities whose IDs are also WBS IDs get new IDs in file order, as in
//! MPXJ, so the same file always gives the same output.

use zaf_mpp::{read_pmxml_bytes, read_xer_bytes, Project};

/// WBS IDs 1 to `COUNT`, each with one activity whose ID is also a WBS ID.
/// Activities are in the file in descending ID order, so file order differs
/// from both WBS order and ID order.
const COUNT: i32 = 12;
const PARSES: usize = 20;

fn xer() -> String {
    let mut s = String::from(
        "ERMHDR\t19.12\t2023-04-17\tProject\tadmin\tAdmin\tdb\tProject Management\tUSD\r\n\
         %T\tPROJECT\r\n%F\tproj_id\tproj_short_name\texport_flag\r\n%R\t100\tPRJ\tY\r\n\
         %T\tPROJWBS\r\n%F\twbs_id\tparent_wbs_id\tproj_id\twbs_name\twbs_short_name\tseq_num\r\n",
    );
    for id in 1..=COUNT {
        s.push_str(&format!("%R\t{id}\t\t100\tW{id}\tw{id}\t{id}\r\n"));
    }
    s.push_str("%T\tTASK\r\n%F\ttask_id\tproj_id\twbs_id\ttask_name\ttask_code\ttask_type\r\n");
    for id in (1..=COUNT).rev() {
        s.push_str(&format!("%R\t{id}\t100\t{id}\tA{id}\tA{id}\tTT_Task\r\n"));
    }
    s.push_str("%E\r\n");
    s
}

fn pmxml() -> String {
    let mut s = String::from("<APIBusinessObjects><Project><ObjectId>100</ObjectId><Id>PRJ</Id>");
    for id in 1..=COUNT {
        s.push_str(&format!(
            "<WBS><ObjectId>{id}</ObjectId><Code>w{id}</Code><Name>W{id}</Name>\
             <SequenceNumber>{id}</SequenceNumber></WBS>"
        ));
    }
    for id in (1..=COUNT).rev() {
        s.push_str(&format!(
            "<Activity><ObjectId>{id}</ObjectId><WBSObjectId>{id}</WBSObjectId>\
             <Id>A{id}</Id><Name>A{id}</Name></Activity>"
        ));
    }
    s.push_str("</Project></APIBusinessObjects>");
    s
}

fn check(parse: impl Fn() -> Project) {
    let first = parse();
    assert_eq!(first.tasks.len(), 2 * COUNT as usize);
    for id in 1..=COUNT {
        let named = |name: String| {
            first
                .tasks
                .iter()
                .find(|t| t.name.as_deref() == Some(name.as_str()))
                .unwrap_or_else(|| panic!("no task {name}"))
        };
        assert_eq!(named(format!("W{id}")).unique_id, id);
        // The first activity in the file, the one with the highest ID, takes
        // the first free ID.
        let activity = named(format!("A{id}"));
        assert_eq!(activity.unique_id, COUNT + 1 + (COUNT - id), "A{id}");
        assert_eq!(activity.parent_task_unique_id, Some(id));
    }

    let json = serde_json::to_string(&first).expect("json");
    for _ in 1..PARSES {
        assert_eq!(serde_json::to_string(&parse()).expect("json"), json);
    }
}

#[test]
fn xer_clashing_activity_ids_follow_file_order() {
    let text = xer();
    check(|| read_xer_bytes(text.as_bytes()).expect("XER"));
}

#[test]
fn pmxml_clashing_activity_ids_follow_file_order() {
    let text = pmxml();
    check(|| read_pmxml_bytes(text.as_bytes()).expect("PMXML"));
}
