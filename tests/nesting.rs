//! Part of zaf-mpp. Licensed under the GNU Lesser General Public License,
//! version 2.1 or later.
//!
//! Input hardening: bounded nesting depth and ranges. Nesting deeper than
//! [`MAX_NESTING_DEPTH`] is refused with a typed error. Inputs are
//! generated here, and parsing runs on threads with a fixed stack size.

use zaf_mpp::{
    read_pmxml_bytes, read_xer_bytes, MppError, Project, MAX_NESTING_DEPTH, MAX_OUTLINE_DEPTH,
    MAX_WBS_TEXT_BYTES,
};

const SMALL_STACK: usize = 256 * 1024;

/// Stack for a parse that reaches the recursive parsers at full depth.
/// An unoptimised build uses several times more stack per level than a
/// release build, so debug runs get more room.
const fn limit_stack(release: usize) -> usize {
    if cfg!(debug_assertions) {
        2 * 1024 * 1024
    } else {
        release
    }
}

/// Run `f` on a fresh thread with a `stack` byte stack.
fn on_stack<T: Send + 'static>(stack: usize, f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(stack)
        .spawn(f)
        .expect("spawn")
        .join()
        .expect("thread finished")
}

fn assert_nesting_error(result: Result<Project, MppError>) {
    match result {
        Err(e) => assert_eq!(e.kind(), "nesting_too_deep", "unexpected error: {e}"),
        Ok(_) => panic!("expected a nesting error, got a project"),
    }
}

/// PMXML whose elements nest `depth` deep, root included.
fn nested_pmxml(depth: usize) -> String {
    let inner = depth.saturating_sub(1);
    format!(
        "<APIBusinessObjects>{}{}</APIBusinessObjects>",
        "<a>".repeat(inner),
        "</a>".repeat(inner)
    )
}

#[test]
fn pmxml_one_over_limit_is_refused() {
    let text = nested_pmxml(MAX_NESTING_DEPTH + 1);
    assert_nesting_error(on_stack(SMALL_STACK, move || {
        read_pmxml_bytes(text.as_bytes())
    }));
}

#[test]
fn pmxml_far_over_limit_is_refused() {
    let text = nested_pmxml(MAX_NESTING_DEPTH * 4);
    assert_nesting_error(on_stack(SMALL_STACK, move || {
        read_pmxml_bytes(text.as_bytes())
    }));
}

#[test]
fn pmxml_at_limit_is_accepted() {
    let text = nested_pmxml(MAX_NESTING_DEPTH);
    let result = on_stack(limit_stack(512 * 1024), move || {
        read_pmxml_bytes(text.as_bytes())
    });
    if let Err(e) = result {
        assert_ne!(e.kind(), "nesting_too_deep", "rejected at the limit: {e}");
    }
}

#[test]
fn pmxml_namespace_declarations_are_bounded() {
    let names: String = (0..200).map(|i| format!(" xmlns:p{i}='u{i}'")).collect();
    let text = format!("<APIBusinessObjects{names}><Project/></APIBusinessObjects>");
    let err = read_pmxml_bytes(text.as_bytes()).expect_err("too many declarations");
    assert_eq!(err.kind(), "corrupt", "{err}");

    let attributes: String = (0..1100).map(|i| format!(" a{i}='v'")).collect();
    let text = format!("<APIBusinessObjects{attributes}><Project/></APIBusinessObjects>");
    let err = read_pmxml_bytes(text.as_bytes()).expect_err("too many attributes");
    assert_eq!(err.kind(), "corrupt", "{err}");
}

#[test]
fn pmxml_with_a_declaration_on_every_element_parses() {
    let xsi = "xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance' xsi:nil='true'";
    let text = format!(
        "<APIBusinessObjects xmlns='http://xmlns.oracle.com/Primavera/P6/V8.3/API/BusinessObjects'>\
         <Project><ObjectId>1</ObjectId>{}</Project></APIBusinessObjects>",
        format!("<Note {xsi}/>").repeat(5000)
    );
    read_pmxml_bytes(text.as_bytes()).expect("PMXML");
}

#[test]
fn pre_scan_hides_nothing() {
    let depth = MAX_NESTING_DEPTH - 1;
    let open = "<a>".repeat(depth - 1);
    let close = "</a>".repeat(depth - 1);
    let fake = "<b>".repeat(MAX_NESTING_DEPTH * 2);

    // Markup inside comments, CDATA and attribute values is not nesting.
    for hidden in [
        format!("<!--{fake}-->"),
        format!("<![CDATA[{fake}]]>"),
        format!("<c x=\"{}\"/>", ">".repeat(10)),
    ] {
        let text = format!("<APIBusinessObjects>{open}{hidden}{close}</APIBusinessObjects>");
        assert!(
            zaf_mpp::xml_nesting_depth_full(&text) <= MAX_NESTING_DEPTH,
            "counted hidden markup: {hidden:.40}"
        );
        if let Err(e) = read_pmxml_bytes(text.as_bytes()) {
            assert_ne!(e.kind(), "nesting_too_deep", "{e}");
        }
    }

    // Real elements whose attribute values hold `>` still count.
    let deep = MAX_NESTING_DEPTH + 1;
    let text = format!(
        "<APIBusinessObjects>{}{}</APIBusinessObjects>",
        "<a x=\">\" y='/>'>".repeat(deep - 1),
        "</a>".repeat(deep - 1)
    );
    assert_eq!(zaf_mpp::xml_nesting_depth_full(&text), deep);
    assert_nesting_error(on_stack(SMALL_STACK, move || {
        read_pmxml_bytes(text.as_bytes())
    }));
}

/// Minimal XER with one default calendar, one project and the given WBS
/// and activity rows (`%R` lines without the trailing line break).
fn xer(clndr_data: &str, wbs_rows: &[String], task_rows: &[String]) -> String {
    let mut s = String::new();
    s.push_str("ERMHDR\t19.12\t2023-04-17\tProject\tadmin\tAdmin\tdb\tProject Management\tUSD\r\n");
    s.push_str("%T\tCALENDAR\r\n");
    s.push_str("%F\tclndr_id\tdefault_flag\tclndr_name\tbase_clndr_id\tclndr_data\r\n");
    s.push_str(&format!("%R\t500\tY\tStandard\t\t{clndr_data}\r\n"));
    s.push_str("%T\tPROJECT\r\n");
    s.push_str("%F\tproj_id\tproj_short_name\texport_flag\tclndr_id\tname_sep_char\r\n");
    s.push_str("%R\t100\tPRJ\tY\t500\t.\r\n");
    s.push_str("%T\tPROJWBS\r\n");
    s.push_str("%F\twbs_id\tparent_wbs_id\tproj_id\twbs_name\twbs_short_name\tseq_num\r\n");
    for row in wbs_rows {
        s.push_str(row);
        s.push_str("\r\n");
    }
    s.push_str("%T\tTASK\r\n");
    s.push_str("%F\ttask_id\tproj_id\twbs_id\ttask_name\ttask_code\ttask_type\tclndr_id\ttarget_start_date\ttarget_end_date\r\n");
    for row in task_rows {
        s.push_str(row);
        s.push_str("\r\n");
    }
    s.push_str("%E\r\n");
    s
}

const WEEKDAYS: &str = "(0||CalendarData()((0||DaysOfWeek()((0||2()((0||0(s|08:00|f|16:00)())))(0||3()((0||0(s|08:00|f|16:00)())))(0||4()((0||0(s|08:00|f|16:00)())))(0||5()((0||0(s|08:00|f|16:00)())))(0||6()((0||0(s|08:00|f|16:00)())))))))";

#[test]
fn xer_calendar_over_limit_is_refused() {
    let levels = MAX_NESTING_DEPTH + 1;
    let data = format!("{}{}", "(0||a()(".repeat(levels), "))".repeat(levels));
    let text = xer(&data, &[], &[]);
    assert_nesting_error(on_stack(limit_stack(SMALL_STACK), move || {
        read_xer_bytes(text.as_bytes())
    }));

    // At the limit the calendar still reads.
    let at = MAX_NESTING_DEPTH;
    let data = format!("{}{}", "(0||a()(".repeat(at), "))".repeat(at));
    let text = xer(&data, &[], &[]);
    on_stack(limit_stack(SMALL_STACK), move || {
        read_xer_bytes(text.as_bytes())
    })
    .expect("parses at the limit");
}

/// WBS rows forming one parent chain `len` deep, short names "w".
fn wbs_chain_rows(len: usize) -> Vec<String> {
    (0..len)
        .map(|i| {
            let parent = if i == 0 {
                String::new()
            } else {
                (1000 + i - 1).to_string()
            };
            format!("%R\t{}\t{parent}\t100\tW\tw\t1", 1000 + i)
        })
        .collect()
}

fn pmxml_wbs_chain(len: usize) -> String {
    let mut s = String::from("<APIBusinessObjects><Project><ObjectId>100</ObjectId><Id>PRJ</Id><WBSCodeSeparator>.</WBSCodeSeparator>");
    for i in 0..len {
        s.push_str(&format!("<WBS><ObjectId>{}</ObjectId>", 1000 + i));
        if i > 0 {
            s.push_str(&format!(
                "<ParentObjectId>{}</ParentObjectId>",
                1000 + i - 1
            ));
        }
        s.push_str("<Code>w</Code><Name>W</Name></WBS>");
    }
    s.push_str("</Project></APIBusinessObjects>");
    s
}

fn assert_chain_at_limit(project: &Project) {
    let deepest = project
        .tasks
        .iter()
        .max_by_key(|t| t.outline_level)
        .expect("tasks");
    assert_eq!(deepest.outline_level, MAX_OUTLINE_DEPTH as i32);
    let wbs = deepest.wbs.as_deref().expect("wbs");
    assert_eq!(wbs.split('.').count(), MAX_OUTLINE_DEPTH);
    let total: usize = project
        .tasks
        .iter()
        .filter_map(|t| t.wbs.as_ref())
        .map(String::len)
        .sum();
    assert!(total < 2 * MAX_OUTLINE_DEPTH * MAX_OUTLINE_DEPTH, "{total}");
}

#[test]
fn wbs_chain_at_outline_limit_parses() {
    let text = xer(WEEKDAYS, &wbs_chain_rows(MAX_OUTLINE_DEPTH), &[]);
    let project = on_stack(SMALL_STACK, move || read_xer_bytes(text.as_bytes())).expect("XER");
    assert_chain_at_limit(&project);

    let text = pmxml_wbs_chain(MAX_OUTLINE_DEPTH);
    let project = on_stack(SMALL_STACK, move || read_pmxml_bytes(text.as_bytes())).expect("PMXML");
    assert_chain_at_limit(&project);
}

#[test]
fn wbs_chain_over_outline_limit_is_refused() {
    let text = xer(WEEKDAYS, &wbs_chain_rows(MAX_OUTLINE_DEPTH + 1), &[]);
    assert_nesting_error(on_stack(SMALL_STACK, move || {
        read_xer_bytes(text.as_bytes())
    }));

    let text = pmxml_wbs_chain(MAX_OUTLINE_DEPTH + 1);
    assert_nesting_error(on_stack(SMALL_STACK, move || {
        read_pmxml_bytes(text.as_bytes())
    }));

    // An activity under the deepest WBS is one level deeper still.
    let deepest_wbs = 1000 + MAX_OUTLINE_DEPTH - 1;
    let tasks = vec![format!(
        "%R\t2000\t100\t{deepest_wbs}\tA\tA1\tTT_Task\t500\t\t"
    )];
    let text = xer(WEEKDAYS, &wbs_chain_rows(MAX_OUTLINE_DEPTH), &tasks);
    assert_nesting_error(on_stack(SMALL_STACK, move || {
        read_xer_bytes(text.as_bytes())
    }));
}

fn total_wbs_bytes(project: &Project) -> usize {
    project
        .tasks
        .iter()
        .filter_map(|t| t.wbs.as_ref())
        .map(String::len)
        .sum()
}

#[test]
fn wbs_separator_is_kept_in_full() {
    let xer_with = |separator: &str| {
        xer(WEEKDAYS, &wbs_chain_rows(2), &[]).replace(
            "%R\t100\tPRJ\tY\t500\t.",
            &format!("%R\t100\tPRJ\tY\t500\t{separator}"),
        )
    };
    let pmxml_with = |separator: &str| {
        pmxml_wbs_chain(2).replace(
            "<WBSCodeSeparator>.</WBSCodeSeparator>",
            &format!("<WBSCodeSeparator>{separator}</WBSCodeSeparator>"),
        )
    };
    // An empty separator falls back to ".".
    for (separator, code) in [
        ("--", "w--w"),
        ("-", "w-w"),
        ("\u{e9}:", "w\u{e9}:w"),
        ("", "w.w"),
    ] {
        let projects = [
            read_xer_bytes(xer_with(separator).as_bytes()).expect("XER"),
            read_pmxml_bytes(pmxml_with(separator).as_bytes()).expect("PMXML"),
        ];
        for project in projects {
            let codes: Vec<_> = project.tasks.iter().map(|t| t.wbs.as_deref()).collect();
            assert!(codes.contains(&Some(code)), "{separator:?}: {codes:?}");
        }
    }
}

#[test]
fn long_wbs_separator_counts_towards_the_text_limit() {
    // Each level adds the separator again: 1024 levels of a 1 KiB separator
    // would take about 512 MiB in total.
    let separator = ":".repeat(1024);
    let text = xer(WEEKDAYS, &wbs_chain_rows(MAX_OUTLINE_DEPTH), &[]).replace(
        "%R\t100\tPRJ\tY\t500\t.",
        &format!("%R\t100\tPRJ\tY\t500\t{separator}"),
    );
    assert_output_too_large(read_xer_bytes(text.as_bytes()));
    let text = pmxml_wbs_chain(MAX_OUTLINE_DEPTH).replace(
        "<WBSCodeSeparator>.</WBSCodeSeparator>",
        &format!("<WBSCodeSeparator>{separator}</WBSCodeSeparator>"),
    );
    assert_output_too_large(read_pmxml_bytes(text.as_bytes()));
}

/// Code length per WBS short name in the budget tests, and the number of
/// tasks carrying it that exactly fill the budget.
const CODE: usize = 64 * 1024;
const FILL: usize = MAX_WBS_TEXT_BYTES / CODE;

/// XER with one WBS whose code is `CODE` bytes and `activities` activities
/// under it, each carrying that code.
fn xer_with_long_code(activities: usize) -> String {
    let wbs = vec![format!("%R\t1000\t\t100\tW\t{}\t1", "w".repeat(CODE))];
    let tasks: Vec<String> = (0..activities)
        .map(|i| format!("%R\t{}\t100\t1000\tA\tA{i}\tTT_Task\t500\t\t", 2000 + i))
        .collect();
    xer(WEEKDAYS, &wbs, &tasks)
}

fn pmxml_with_long_code(activities: usize) -> String {
    let mut s = format!(
        "<APIBusinessObjects><Project><ObjectId>100</ObjectId><Id>PRJ</Id><WBS><ObjectId>1000</ObjectId><Code>{}</Code></WBS>",
        "w".repeat(CODE)
    );
    for i in 0..activities {
        s.push_str(&format!(
            "<Activity><ObjectId>{}</ObjectId><Id>A{i}</Id><WBSObjectId>1000</WBSObjectId></Activity>",
            2000 + i
        ));
    }
    s.push_str("</Project></APIBusinessObjects>");
    s
}

fn assert_output_too_large(result: Result<Project, MppError>) {
    match result {
        Err(e) => assert_eq!(e.kind(), "output_too_large", "unexpected error: {e}"),
        Ok(_) => panic!("expected an output size error, got a project"),
    }
}

#[test]
fn wbs_text_within_budget_parses() {
    // The WBS row and FILL - 1 activities: exactly the budget.
    let project = read_xer_bytes(xer_with_long_code(FILL - 1).as_bytes()).expect("XER");
    assert_eq!(total_wbs_bytes(&project), MAX_WBS_TEXT_BYTES);
    drop(project);
    let project = read_pmxml_bytes(pmxml_with_long_code(FILL - 1).as_bytes()).expect("PMXML");
    assert_eq!(total_wbs_bytes(&project), MAX_WBS_TEXT_BYTES);
}

#[test]
fn wbs_text_over_budget_is_refused() {
    assert_output_too_large(read_xer_bytes(xer_with_long_code(FILL).as_bytes()));
    assert_output_too_large(read_pmxml_bytes(pmxml_with_long_code(FILL).as_bytes()));
}

#[test]
fn repeated_wbs_rows_parse() {
    let rows = vec![
        "%R\t1000\t\t100\tW\tw\t1".to_string(),
        "%R\t1001\t1000\t100\tW\tw\t1".to_string(),
        "%R\t1001\t1000\t100\tW\tw\t1".to_string(),
        "%R\t1002\t1001\t100\tW\tw\t1".to_string(),
    ];
    let tasks = vec!["%R\t2000\t100\t1001\tA\tA1\tTT_Task\t500\t\t".to_string()];
    let text = xer(WEEKDAYS, &rows, &tasks);
    let project = read_xer_bytes(text.as_bytes()).expect("parses");
    assert_eq!(project.tasks.len(), rows.len() + tasks.len());
}

#[test]
fn dates_outside_year_range_are_missing() {
    let wbs = vec!["%R\t1000\t\t100\tW\tw\t1".to_string()];
    for (start, end) in [
        ("999-12-31 00:00", "10000-01-01 00:00"),
        ("2000-01-03 00:00", "2099-12-31 16:00"),
    ] {
        let tasks = vec![format!(
            "%R\t2000\t100\t1000\tA\tA1\tTT_Task\t500\t{start}\t{end}"
        )];
        // An exception outside the year range, and one inside it.
        let calendar = WEEKDAYS.replace(
            ")))))",
            ")))))(0||Exceptions()((0||0(d|3000000)())(0||0(d|45292)())))",
        );
        let text = xer(&calendar, &wbs, &tasks);
        let result = on_stack(SMALL_STACK, move || read_xer_bytes(text.as_bytes()));
        let project = result.expect("parses");
        let summary = project.tasks.iter().find(|t| t.summary).expect("summary");
        if start.starts_with("2000") {
            let hours = summary.duration.expect("summary duration").value;
            assert!(hours > 1.0e5, "a century of working hours: {hours}");
        } else {
            assert!(summary.start.is_none() && summary.finish.is_none());
        }
    }
}

/// Small deterministic generator (xorshift64*), no dependency.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// A document of up to `depth` levels mixing elements, self-closing
/// elements, comments, CDATA, processing instructions and attribute
/// values holding `<`, `>` and `/`, sometimes cut short. Most documents
/// are well formed; the rest also carry markup `roxmltree` rejects.
fn random_document(rng: &mut Rng, depth: usize) -> String {
    let well_formed = rng.below(4) != 0;
    const EXTRAS: &[&str] = &[
        "<e/>",
        "<!-- <x><y> -->",
        "<!--> \" -->",
        "<!---> ' -->",
        "<![CDATA[<x><y>]]>",
        "<?pi <x> ?>",
        "text > more",
        "<e a=\"<\"/>",
        "<e a='/'></e>",
    ];
    const OPENS: &[&str] = &[
        "<a>",
        "<a b=\">\">",
        "<a b='/>'>",
        "<a b=\"x\" c='y'>",
        "<a\n>",
    ];
    let mut s = String::from("<APIBusinessObjects>");
    for _ in 1..depth {
        if rng.below(4) == 0 {
            let extra = EXTRAS[rng.below(EXTRAS.len() as u64) as usize];
            if !well_formed || !extra.contains("\"<\"") {
                s.push_str(extra);
            }
        }
        s.push_str(OPENS[rng.below(OPENS.len() as u64) as usize]);
    }
    for _ in 1..depth {
        s.push_str("</a>");
    }
    s.push_str("</APIBusinessObjects>");
    if rng.below(8) == 0 {
        let cut = rng.below(s.len() as u64 + 1) as usize;
        let cut = (0..=cut)
            .rev()
            .find(|&i| s.is_char_boundary(i))
            .unwrap_or(0);
        s.truncate(cut);
    }
    s
}

/// Real element depth of a parsed document, counted without recursion:
/// nodes come in document order, so each parent's depth is known first.
fn tree_depth(doc: &roxmltree::Document) -> usize {
    let mut depth = vec![0usize; doc.descendants().count() + 1];
    let mut deepest = 0;
    for node in doc.descendants() {
        let parent = node.parent().map_or(0, |p| depth[p.id().get_usize()]);
        let own = parent + usize::from(node.is_element());
        depth[node.id().get_usize()] = own;
        deepest = deepest.max(own);
    }
    deepest
}

#[test]
fn random_nesting_is_handled() {
    let seed: u64 = std::env::var("ZAF_MPP_NESTING_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0x5EED_F00D);
    eprintln!("random nesting seed {seed} (set ZAF_MPP_NESTING_SEED to repeat)");
    let mut rng = Rng(seed);
    let mut accepted = 0;
    for case in 0..2_000 {
        // Half the cases sit close to the limit, the rest anywhere.
        let depth = if case % 2 == 0 {
            MAX_NESTING_DEPTH - 8 + rng.below(16) as usize
        } else {
            rng.below(5_001) as usize
        };
        let text = random_document(&mut rng, depth);
        let ctx = format!("seed {seed}, case {case}, depth {depth}");

        let input = text.clone();
        // Every outcome is fine as long as the thread returns.
        on_stack(limit_stack(SMALL_STACK), move || {
            let _ = read_pmxml_bytes(input.as_bytes());
        });

        // Reference parse on a large stack: wherever roxmltree accepts the
        // document, the pre-scan must not report less than its depth.
        let input = text.clone();
        let real = on_stack(64 * 1024 * 1024, move || {
            roxmltree::Document::parse(&input)
                .ok()
                .map(|doc| tree_depth(&doc))
        });
        if let Some(real) = real {
            accepted += 1;
            let scanned = zaf_mpp::xml_nesting_depth_full(&text);
            assert!(scanned >= real, "{ctx}: pre-scan {scanned} < real {real}");
        }
    }
    assert!(
        accepted >= 500,
        "seed {seed}: only {accepted} well-formed documents"
    );
}

#[test]
fn real_fixtures_stay_far_below_limit() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/mpxj/junit/data");
    if !root.exists() {
        eprintln!("skipping: corpus not found, run scripts/fetch-test-data.sh first");
        return;
    }
    let budget = MAX_NESTING_DEPTH / 16;
    let mut stack = vec![root];
    let (mut pmxml, mut xer_files) = (0, 0);
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("read_dir") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase);
            let bytes = std::fs::read(&path).expect("read");
            match ext.as_deref() {
                Some("xml") | Some("pmxml") => {
                    let text = String::from_utf8_lossy(&bytes);
                    let depth = zaf_mpp::xml_nesting_depth_full(&text);
                    assert!(depth <= budget, "{}: depth {depth}", path.display());
                    if text.contains("<APIBusinessObjects") {
                        pmxml += 1;
                        read_pmxml_bytes(&bytes)
                            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                    }
                }
                Some("xer") => {
                    xer_files += 1;
                    let text = String::from_utf8_lossy(&bytes);
                    let depth = text
                        .lines()
                        .filter(|l| l.contains("CalendarData"))
                        .map(paren_depth)
                        .max()
                        .unwrap_or(0);
                    assert!(depth <= budget, "{}: depth {depth}", path.display());
                    read_xer_bytes(&bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                }
                _ => {}
            }
        }
    }
    assert!(pmxml > 0 && xer_files > 0, "corpus has PMXML and XER files");
}

/// Record nesting of a structured-text line: each record level opens two
/// parentheses (the record and its child list), so half the deepest raw
/// parenthesis nesting, rounded up.
fn paren_depth(line: &str) -> usize {
    let (mut depth, mut deepest) = (0usize, 0usize);
    for b in line.bytes() {
        match b {
            b'(' => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            b')' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    deepest.div_ceil(2)
}
