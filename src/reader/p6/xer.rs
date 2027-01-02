//! Ported from MPXJ: src/main/java/org/mpxj/primavera/XerFile.java,
//! XerContextReader.java, XerProjectReader.java and
//! org/mpxj/common/Tokenizer.java. Copyright (c) Packwood Software, Jon
//! Iles. Licensed under the GNU Lesser General Public License, version 2.1
//! or later.
//!
//! Reader for Primavera P6 XER exports: a tab-delimited text format where
//! `%T` records open a table, `%F` records name its columns, `%R` records
//! carry rows, and `%E` ends the file. Parsed rows for the tables this
//! crate models are translated into the shared [`P6Data`] representation;
//! the rows of some others are counted, and the rest is skipped.

use std::borrow::Cow;
use std::collections::HashMap;

use super::structured_text::{self, StructuredTextRecord};
use super::*;
use crate::error::{corrupt, MppError, MppResult};
use crate::model::Project;
use crate::reader::depth::MAX_NESTING_DEPTH;

/// Read and parse an XER file already loaded into memory.
pub(crate) fn read_xer_bytes(bytes: &[u8]) -> MppResult<Project> {
    let text = decode(bytes);
    let mut data = parse(&text)?;
    data.file_len = bytes.len();
    build_project(data)
}

/// Character decoding. MPXJ defaults to Windows-1252 and lets callers
/// override; with no caller-supplied charset this port instead tries UTF-8
/// first (newer P6 versions can export UTF-8) and falls back to
/// Windows-1252, which cannot fail (every byte maps somewhere).
fn decode(bytes: &[u8]) -> Cow<'_, str> {
    match std::str::from_utf8(bytes) {
        Ok(s) => Cow::Borrowed(s),
        Err(_) => bytes.iter().map(|&b| cp1252_char(b)).collect(),
    }
}

/// Windows-1252 to Unicode. Identical to Latin-1 outside 0x80..=0x9F.
fn cp1252_char(b: u8) -> char {
    const HIGH: [char; 32] = [
        '\u{20AC}', '\u{81}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}',
        '\u{2021}', '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{8D}',
        '\u{017D}', '\u{8F}', '\u{90}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}',
        '\u{2013}', '\u{2014}', '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}', '\u{0153}',
        '\u{9D}', '\u{017E}', '\u{0178}',
    ];
    match b {
        0x80..=0x9F => HIGH[(b - 0x80) as usize],
        other => other as char,
    }
}

/// Characters that numbers in the file are written with.
#[derive(Debug, Clone, Copy)]
struct Separators {
    decimal: char,
    group: char,
}

/// One `%R` row split into fields. Field 0 is the "%R" tag itself. A column
/// is asked for by its index (see [`Table::column`]); an empty field is
/// absent.
struct Row<'r, 'a> {
    fields: &'r [Cow<'a, str>],
    separators: Separators,
}

impl<'a> Row<'_, 'a> {
    fn str(&self, column: usize) -> Option<&str> {
        let value: &str = self.fields.get(column)?;
        (!value.is_empty()).then_some(value)
    }

    fn string(&self, column: usize) -> Option<Cow<'a, str>> {
        self.str(column)?;
        Some(unescape_quotes(self.fields[column].clone()))
    }

    fn i32(&self, column: usize) -> Option<i32> {
        trim(self.str(column)?).parse().ok()
    }

    /// Numeric field, honouring the file's currency separators the way
    /// XerFile's DecimalFormat reparse does.
    fn f64(&self, column: usize) -> Option<f64> {
        let raw = trim(self.str(column)?);
        let Separators { decimal, group } = self.separators;
        // `plain_number` takes a point as the decimal separator.
        if decimal == '.' && group == ',' {
            if let Some(value) = plain_number(raw) {
                return Some(value);
            }
        }
        if !raw.contains(group) && (decimal == '.' || !raw.contains(decimal)) {
            return raw.parse().ok();
        }
        let normalised: String = raw
            .chars()
            .filter(|&c| c != group)
            .map(|c| if c == decimal { '.' } else { c })
            .collect();
        normalised.parse().ok()
    }

    fn datetime(&self, column: usize) -> Option<MppDateTime> {
        parse_datetime(self.str(column)?)
    }

    fn flag(&self, column: usize) -> bool {
        self.str(column) == Some("Y")
    }
}

/// `text.trim()`, which is slow when there is nothing to trim.
fn trim(text: &str) -> &str {
    match text.as_bytes() {
        [only] if only.is_ascii_graphic() => text,
        [first, .., last] if first.is_ascii_graphic() && last.is_ascii_graphic() => text,
        _ => text.trim(),
    }
}

/// The value of a number of up to 15 digits such as `-12.5`, with a digit on
/// each side of the point if it has one. `None` for any other text, which
/// `str::parse` may still be able to read.
///
/// Such a number is an integer over a power of ten, both of which an `f64`
/// holds exactly, so dividing them rounds once, to the same value as
/// `str::parse`.
fn plain_number(text: &str) -> Option<f64> {
    const POWERS: [f64; 16] = [
        1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15,
    ];
    let text = text.as_bytes();
    let (negative, digits) = match text {
        [b'-', rest @ ..] => (true, rest),
        _ => (false, text),
    };
    if digits.is_empty() || digits.len() > 16 {
        return None;
    }
    let mut integer = 0u64;
    let mut point = None;
    for (i, &c) in digits.iter().enumerate() {
        match c {
            b'0'..=b'9' => integer = integer * 10 + u64::from(c - b'0'),
            b'.' if point.is_none() && i > 0 => point = Some(i),
            _ => return None,
        }
    }
    let decimals = match point {
        Some(point) => digits.len() - 1 - point,
        None if digits.len() > 15 => return None,
        None => 0,
    };
    if point.is_some() && decimals == 0 {
        return None;
    }
    let value = integer as f64 / POWERS[decimals];
    Some(if negative { -value } else { value })
}

/// XER escapes a literal `"` as `""`, ported from XerFile.unescapeQuotes.
fn unescape_quotes(value: Cow<str>) -> Cow<str> {
    if value.contains("\"\"") {
        Cow::Owned(value.replace("\"\"", "\""))
    } else {
        value
    }
}

/// A table found in the scan. Its rows are kept as lines and split into
/// fields only while they are read, so the file's text is never copied as a
/// whole.
#[derive(Debug, Default)]
struct Table<'a> {
    /// The `%F` record in lower case, tag included.
    header: Vec<Cow<'a, str>>,
    rows: Vec<&'a str>,
}

impl<'a> Table<'a> {
    /// Index of the column `name` (in lower case), the last one if several
    /// have it. `usize::MAX`, which no row has, if none does.
    fn column(&self, name: &str) -> usize {
        let index = self.header.iter().skip(1).rposition(|c| c == name);
        index.map_or(usize::MAX, |i| i + 1)
    }

    /// Make room in `items` for one from each row. Rows too short to be real
    /// ones are not all counted: an item can take far more memory than they
    /// do.
    fn reserve<T>(&self, items: &mut Vec<T>) {
        const SHORTEST: usize = 32;
        let length: usize = self.rows.iter().map(|row| row.len()).sum();
        items.reserve_exact(self.rows.len().min(length / SHORTEST));
    }

    /// Call `read` with the first `width` fields of each row.
    fn for_each_row(
        &self,
        width: usize,
        separators: Separators,
        mut read: impl FnMut(&Row<'_, 'a>),
    ) {
        let mut fields = Vec::with_capacity(width);
        for line in &self.rows {
            split_fields(line, width, &mut fields);
            read(&Row {
                fields: &fields,
                separators,
            });
        }
    }
}

/// Declares the columns read from a table: a struct with the index of each,
/// so that they are looked up once for the table and not for each row.
macro_rules! columns {
    ($name:ident { $($column:ident),* $(,)? }) => {
        #[derive(Debug)]
        struct $name {
            $($column: usize,)*
        }

        impl $name {
            fn of(table: &Table) -> Self {
                $name {
                    $($column: table.column(stringify!($column)),)*
                }
            }

            /// How many fields of a row it takes to have all of these.
            fn width(&self) -> usize {
                let found = [$(self.$column),*].into_iter().filter(|&i| i != usize::MAX);
                found.max().map_or(0, |last| last + 1)
            }
        }
    };
}

columns!(CurrencyColumns {
    curr_short_name,
    decimal_symbol,
    digit_group_symbol,
    curr_symbol,
    decimal_digit_cnt,
});

columns!(ScheduleOptionColumns {
    sched_retained_logic,
    sched_progress_override,
    sched_calendar_on_relationship_lag,
    sched_lag_early_start_flag,
    proj_id,
});

columns!(ProjectColumns {
    proj_id,
    proj_short_name,
    export_flag,
    last_recalc_date,
    plan_start_date,
    scd_end_date,
    plan_end_date,
    critical_drtn_hr_cnt,
    critical_path_type,
    clndr_id,
    name_sep_char,
});

columns!(CalendarColumns {
    clndr_id,
    clndr_name,
    base_clndr_id,
    default_flag,
    day_hr_cnt,
    week_hr_cnt,
    month_hr_cnt,
    clndr_data,
});

columns!(WbsColumns {
    wbs_id,
    parent_wbs_id,
    proj_id,
    wbs_name,
    wbs_short_name,
    seq_num,
});

columns!(ActivityKeyColumns {
    task_id,
    proj_id,
    wbs_id,
    task_code,
});

// In the order of `UNREAD_DATES`.
columns!(UnreadDateColumns {
    expect_end_date,
    suspend_date,
    resume_date,
});

columns!(ActivityColumns {
    task_name,
    task_code,
    task_type,
    status_code,
    clndr_id,
    target_drtn_hr_cnt,
    remain_drtn_hr_cnt,
    complete_pct_type,
    phys_complete_pct,
    act_start_date,
    act_end_date,
    suspend_date,
    resume_date,
    restart_date,
    reend_date,
    target_start_date,
    target_end_date,
    early_start_date,
    early_end_date,
    late_start_date,
    late_end_date,
    cstr_type,
    cstr_date,
    cstr_type2,
    cstr_date2,
    external_early_start_date,
    external_late_end_date,
    total_float_hr_cnt,
    free_float_hr_cnt,
    driving_path_flag,
    act_work_qty,
    act_equip_qty,
    remain_work_qty,
    remain_equip_qty,
    target_work_qty,
    target_equip_qty,
});

columns!(RelationColumns {
    task_id,
    pred_task_id,
    task_pred_id,
    pred_type,
    lag_hr_cnt,
    proj_id,
    pred_proj_id,
});

columns!(ResourceColumns {
    rsrc_id,
    rsrc_name,
    rsrc_short_name,
    email_addr,
    rsrc_type,
    clndr_id,
});

columns!(RateColumns {
    rsrc_id,
    start_date,
    cost_per_qty,
    max_qty_per_hr,
});

columns!(AssignmentColumns {
    taskrsrc_id,
    task_id,
    rsrc_id,
    act_start_date,
    act_end_date,
    restart_date,
    reend_date,
    target_start_date,
    target_end_date,
    remain_qty,
    act_reg_qty,
    act_ot_qty,
    target_cost,
    remain_cost,
    act_reg_cost,
    act_ot_cost,
    target_qty_per_hr,
});

/// What a project's SCHEDOPTIONS row says.
#[derive(Debug, Default, Clone, Copy)]
struct ScheduleOptions {
    progress_mode: Option<ProgressMode>,
    lag_calendar: Option<LagCalendar>,
    start_to_start_lag_from: Option<StartToStartLagFrom>,
}

fn parse(text: &str) -> MppResult<P6Data<'_>> {
    // In the order of `REQUIRED_TABLES`.
    let mut tables: [Option<Table>; REQUIRED_TABLES.len()] = Default::default();
    let mut current: Option<usize> = None;
    let mut header_currency: Option<Cow<str>> = None;
    let mut saw_header = false;
    let mut unread = UnreadCounts::default();
    // The label and row count of the table being skipped.
    let mut skipped_table: Option<&'static str> = None;
    let mut skipped_rows = 0;
    let mut record = Vec::new();

    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            continue;
        }
        // No table is open before the header.
        if saw_header && line.starts_with("%R\t") {
            match current {
                Some(table) => tables[table].get_or_insert_default().rows.push(line),
                // Rows of a table that is not read are only counted.
                None => skipped_rows += 1,
            }
            continue;
        }
        split_fields(line, usize::MAX, &mut record);

        match &*record[0] {
            "ERMHDR" => {
                saw_header = true;
                header_currency = record.get(8).cloned();
            }
            "%T" => {
                let name = record.get(1).map(|n| n.to_lowercase()).unwrap_or_default();
                if let Some(what) = skipped_table {
                    unread.add(what, skipped_rows);
                }
                skipped_rows = 0;
                skipped_table = unread_table(&name);
                current = REQUIRED_TABLES.iter().position(|t| *t == name);
            }
            "%F" => {
                if let Some(table) = current {
                    for name in &mut record {
                        if !name
                            .bytes()
                            .all(|b| b.is_ascii() && !b.is_ascii_uppercase())
                        {
                            *name = Cow::Owned(name.to_lowercase());
                        }
                    }
                    tables[table].get_or_insert_default().header = std::mem::take(&mut record);
                }
            }
            "%R" => {
                if let Some(table) = current {
                    tables[table].get_or_insert_default().rows.push(line);
                }
            }
            "%E" => break,
            // A field containing a line break spills onto a following
            // line whose first token is not a record tag; MPXJ treats
            // such lines as (misaligned) data rows. Skipping them keeps
            // every properly-tagged row intact, which is the part that
            // matters for the tables this crate reads.
            _ => {}
        }

        if !saw_header {
            return Err(corrupt("not an XER file: missing ERMHDR record"));
        }
    }

    if !saw_header {
        return Err(MppError::UnsupportedVersion {
            detected: "not an XER file (no ERMHDR header)".to_string(),
        });
    }

    if let Some(what) = skipped_table {
        unread.add(what, skipped_rows);
    }

    // Default currency: the currtype row whose short name matches the
    // header's currency, ported from XerFile.processCurrency. It supplies
    // both the project currency properties and the separators used to
    // parse every numeric field.
    let standard = Separators {
        decimal: '.',
        group: ',',
    };
    let mut separators = standard;
    let mut currency_symbol = None;
    let mut currency_code = None;
    let mut currency_digits = None;
    let mut take_table = |name: &str| {
        let index = REQUIRED_TABLES.iter().position(|t| *t == name);
        index.and_then(|i| tables[i].take()).unwrap_or_default()
    };
    let currtype = take_table("currtype");
    let c = CurrencyColumns::of(&currtype);
    currtype.for_each_row(c.width(), standard, |row| {
        let short_name = row.string(c.curr_short_name);
        let is_default = match (&short_name, &header_currency) {
            (Some(s), Some(h)) => s.eq_ignore_ascii_case(h),
            _ => false,
        };
        if is_default || (header_currency.is_none() && currency_code.is_none()) {
            let symbol = |column| row.str(column).and_then(|s| s.chars().next());
            separators = Separators {
                decimal: symbol(c.decimal_symbol).unwrap_or(standard.decimal),
                group: symbol(c.digit_group_symbol).unwrap_or(standard.group),
            };
            currency_symbol = row.string(c.curr_symbol);
            currency_code = short_name;
            currency_digits = row.i32(c.decimal_digit_cnt);
        }
    });
    if currency_code.is_none() {
        currency_code = header_currency;
    }

    let mut data = P6Data {
        currency_symbol,
        currency_code,
        currency_digits,
        unread,
        ..P6Data::default()
    };

    // Schedule options by project, for the columns a row has a value in.
    // Ported from `TableProjectReader.processScheduleOptions`. Oracle's XER
    // import/export data map for projects lists the same columns in
    // SCHEDOPTIONS.
    let mut options: HashMap<Option<i32>, ScheduleOptions> = HashMap::new();
    let table = take_table("schedoptions");
    let c = ScheduleOptionColumns::of(&table);
    table.for_each_row(c.width(), separators, |row| {
        let options = options.entry(row.i32(c.proj_id)).or_default();
        // How out-of-sequence progress is scheduled: retained logic, else
        // progress override, else actual dates.
        if row.str(c.sched_retained_logic).is_some() {
            options.progress_mode = Some(if row.flag(c.sched_retained_logic) {
                ProgressMode::RetainedLogic
            } else if row.flag(c.sched_progress_override) {
                ProgressMode::ProgressOverride
            } else {
                ProgressMode::ActualDates
            });
        }
        if let Some(value) = row.str(c.sched_calendar_on_relationship_lag) {
            options.lag_calendar = Some(lag_calendar_from_xer(value));
        }
        if let Some(value) = row.str(c.sched_lag_early_start_flag) {
            options.start_to_start_lag_from = Some(start_to_start_lag_from(value));
        }
    });

    let table = take_table("project");
    let c = ProjectColumns::of(&table);
    table.for_each_row(c.width(), separators, |row| {
        let proj_id = row.i32(c.proj_id);
        let options = options.get(&proj_id).copied().unwrap_or_default();
        data.projects.push(P6Project {
            proj_id,
            short_name: row.string(c.proj_short_name),
            name: None,
            export_flag: row.flag(c.export_flag),
            last_recalc_date: row.datetime(c.last_recalc_date),
            plan_start_date: row.datetime(c.plan_start_date),
            scd_end_date: row.datetime(c.scd_end_date),
            // "Must Finish By" in Oracle's data map, and in MPXJ.
            plan_end_date: row.datetime(c.plan_end_date),
            progress_mode: options.progress_mode,
            baseline_id: None,
            critical_drtn_hr_cnt: row.f64(c.critical_drtn_hr_cnt),
            // "CT_DrivPath" = longest path, "CT_TotFloat" = total float,
            // ported from CriticalActivityTypeHelper, which spells the
            // first one this way. Accepted in any case: no file with
            // the longest path setting was found to check it against.
            critical_path_type_is_longest_path: row
                .str(c.critical_path_type)
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("CT_DrivPath")),
            total_float_type: TotalFloatType::default(),
            lag_calendar: options.lag_calendar,
            float_lag_calendar: None,
            start_to_start_lag_from: options.start_to_start_lag_from,
            clndr_id: row.i32(c.clndr_id),
            wbs_code_separator: row.string(c.name_sep_char),
            guid: None,
        });
    });

    // Calendar data nested past the depth limit fails the whole read.
    let mut too_deep = false;
    let mut unread_calendars = 0;
    let table = take_table("calendar");
    let c = CalendarColumns::of(&table);
    table.for_each_row(c.width(), separators, |row| {
        let Some(clndr_id) = row.i32(c.clndr_id) else {
            return;
        };
        let mut calendar = P6Calendar {
            clndr_id,
            name: row.string(c.clndr_name),
            base_clndr_id: row.i32(c.base_clndr_id),
            is_default: row.flag(c.default_flag),
            day_hr_cnt: row.f64(c.day_hr_cnt),
            week_hr_cnt: row.f64(c.week_hr_cnt),
            month_hr_cnt: row.f64(c.month_hr_cnt),
            ..P6Calendar::default()
        };
        if let Some(clndr_data) = row.str(c.clndr_data) {
            match apply_calendar_data(&mut calendar, clndr_data) {
                Ok(all_read) => unread_calendars += usize::from(!all_read),
                Err(structured_text::TooDeep) => too_deep = true,
            }
        }
        data.calendars.push(calendar);
    });
    if too_deep {
        return Err(MppError::NestingTooDeep {
            context: "XER calendar data",
            limit: MAX_NESTING_DEPTH,
        });
    }
    data.unread
        .add("calendars that could not be read", unread_calendars);

    let table = take_table("projwbs");
    let c = WbsColumns::of(&table);
    table.reserve(&mut data.wbs);
    table.for_each_row(c.width(), separators, |row| {
        let Some(wbs_id) = row.i32(c.wbs_id) else {
            return;
        };
        data.wbs.push(P6Wbs {
            wbs_id,
            parent_wbs_id: row.i32(c.parent_wbs_id),
            proj_id: row.i32(c.proj_id),
            name: row.string(c.wbs_name),
            short_name: row.string(c.wbs_short_name),
            seq_num: row.i32(c.seq_num),
        });
    });

    data.activity_rows = Some(ActivityRows::new(take_table("task"), separators));

    let table = take_table("taskpred");
    let c = RelationColumns::of(&table);
    table.reserve(&mut data.relations);
    table.for_each_row(c.width(), separators, |row| {
        let (Some(task_id), Some(pred_task_id)) = (row.i32(c.task_id), row.i32(c.pred_task_id))
        else {
            return;
        };
        data.relations.push(P6Relation {
            task_pred_id: row.i32(c.task_pred_id),
            task_id,
            pred_task_id,
            relation_type: relation_type_from_xer(row.str(c.pred_type)),
            lag_hr_cnt: row.f64(c.lag_hr_cnt),
            proj_id: row.i32(c.proj_id),
            pred_proj_id: row.i32(c.pred_proj_id),
            names: None,
        });
    });

    let table = take_table("rsrc");
    let c = ResourceColumns::of(&table);
    table.reserve(&mut data.resources);
    table.for_each_row(c.width(), separators, |row| {
        let Some(rsrc_id) = row.i32(c.rsrc_id) else {
            return;
        };
        data.resources.push(P6Resource {
            rsrc_id,
            name: row.string(c.rsrc_name),
            short_name: row.string(c.rsrc_short_name),
            email_addr: row.string(c.email_addr),
            resource_type: resource_type_from_xer(row.str(c.rsrc_type)),
            clndr_id: row.i32(c.clndr_id),
            cost_per_qty: None,
            max_qty_per_hr: None,
        });
    });

    // Rate tables: P6 defines entries by start date; the entry with the
    // latest start date carries the resource's current rate and max units
    // (MPXJ keeps the whole table; this model keeps one value). Rows that
    // share the latest start date, such as one row per shift period for a
    // resource on a shift, go to the row later in the file. Both choices
    // are deliberate and differ from MPXJ, which reports the entry in force
    // at the moment the file is read: here a future-dated entry is reported
    // as soon as it exists, so the same file always gives the same output,
    // and same-start shift period rows are not resolved by MPXJ's shift
    // period grouping (MPXJ commit acdc4ce66: a hash map, so the pick
    // depends on how the period IDs hash), because P6 keeps a
    // separate rate per shift period and no single value is right for them.
    // `pmxml.rs` applies the same rule.
    let mut latest_rate = LatestRates::default();
    let table = take_table("rsrcrate");
    let c = RateColumns::of(&table);
    table.for_each_row(c.width(), separators, |row| {
        let Some(rsrc_id) = row.i32(c.rsrc_id) else {
            return;
        };
        let start = row.datetime(c.start_date);
        let entry = latest_rate.entry(rsrc_id).or_insert((None, None, None));
        if entry.0.is_none() || start >= entry.0 {
            *entry = (start, row.f64(c.cost_per_qty), row.f64(c.max_qty_per_hr));
        }
    });
    for resource in &mut data.resources {
        if let Some((_, rate, max_units)) = latest_rate.get(&resource.rsrc_id) {
            resource.cost_per_qty = *rate;
            resource.max_qty_per_hr = *max_units;
        }
    }

    let table = take_table("taskrsrc");
    let c = AssignmentColumns::of(&table);
    table.reserve(&mut data.assignments);
    table.for_each_row(c.width(), separators, |row| {
        let (Some(taskrsrc_id), Some(task_id)) = (row.i32(c.taskrsrc_id), row.i32(c.task_id))
        else {
            return;
        };
        data.assignments.push(P6Assignment {
            taskrsrc_id,
            task_id,
            rsrc_id: row.i32(c.rsrc_id),
            act_start_date: row.datetime(c.act_start_date),
            act_end_date: row.datetime(c.act_end_date),
            restart_date: row.datetime(c.restart_date),
            reend_date: row.datetime(c.reend_date),
            target_start_date: row.datetime(c.target_start_date),
            target_end_date: row.datetime(c.target_end_date),
            remain_qty: row.f64(c.remain_qty),
            act_reg_qty: row.f64(c.act_reg_qty),
            act_ot_qty: row.f64(c.act_ot_qty),
            target_cost: row.f64(c.target_cost),
            remain_cost: row.f64(c.remain_cost),
            act_reg_cost: row.f64(c.act_reg_cost),
            act_ot_cost: row.f64(c.act_ot_cost),
            target_qty_per_hr: row.f64(c.target_qty_per_hr),
        });
    });

    Ok(data)
}

/// Counts of the dates that are not read, by [`UNREAD_DATES`].
#[derive(Debug)]
struct UnreadDates {
    columns: UnreadDateColumns,
    counts: [usize; UNREAD_DATES.len()],
    /// Whether each row of the table has been counted.
    counted: Vec<bool>,
}

impl UnreadDates {
    fn count(&mut self, index: usize, row: &Row) {
        if std::mem::replace(&mut self.counted[index], true) {
            return;
        }
        let c = &self.columns;
        let columns = [c.expect_end_date, c.suspend_date, c.resume_date];
        for (count, column) in self.counts.iter_mut().zip(columns) {
            *count += usize::from(row.str(column).is_some());
        }
    }
}

/// The TASK table, with what places each activity already read.
#[derive(Debug)]
pub(crate) struct ActivityRows<'a> {
    /// The rows that have an activity ID.
    pub keys: Vec<ActivityKey<'a>>,
    table: Table<'a>,
    columns: ActivityColumns,
    width: usize,
    separators: Separators,
    unread_dates: UnreadDates,
    /// The fields of the row being read.
    fields: Vec<Cow<'a, str>>,
}

impl<'a> ActivityRows<'a> {
    fn new(table: Table<'a>, separators: Separators) -> Self {
        let c = ActivityKeyColumns::of(&table);
        let mut keys = Vec::new();
        table.reserve(&mut keys);
        let mut index = 0;
        table.for_each_row(c.width(), separators, |row| {
            if let Some(task_id) = row.i32(c.task_id) {
                keys.push(ActivityKey {
                    task_id,
                    proj_id: row.i32(c.proj_id),
                    wbs_id: row.i32(c.wbs_id),
                    task_code: row.string(c.task_code),
                    index,
                });
            }
            index += 1;
        });
        let columns = ActivityColumns::of(&table);
        let unread_dates = UnreadDates {
            columns: UnreadDateColumns::of(&table),
            counts: [0; UNREAD_DATES.len()],
            counted: vec![false; table.rows.len()],
        };
        ActivityRows {
            keys,
            table,
            width: columns.width().max(unread_dates.columns.width()),
            unread_dates,
            columns,
            separators,
            fields: Vec::new(),
        }
    }

    /// Add the dates that are not read to `unread`, for every activity in the
    /// file. Most were counted by [`read`](Self::read), which splits the whole
    /// row anyway; those of other projects are not read.
    pub(crate) fn count_unread_dates(mut self, keys: &[ActivityKey], unread: &mut UnreadCounts) {
        let width = self.unread_dates.columns.width();
        for key in keys {
            if self.unread_dates.counted[key.index] {
                continue;
            }
            split_fields(self.table.rows[key.index], width, &mut self.fields);
            let row = Row {
                fields: &self.fields,
                separators: self.separators,
            };
            self.unread_dates.count(key.index, &row);
        }
        for (what, count) in UNREAD_DATES.into_iter().zip(self.unread_dates.counts) {
            unread.add(what, count);
        }
    }

    /// Read the whole of one activity.
    pub(crate) fn read(&mut self, key: &ActivityKey) -> P6Activity<'a> {
        split_fields(self.table.rows[key.index], self.width, &mut self.fields);
        let row = Row {
            fields: &self.fields,
            separators: self.separators,
        };
        self.unread_dates.count(key.index, &row);
        let c = &self.columns;
        P6Activity {
            task_id: key.task_id,
            proj_id: key.proj_id,
            wbs_id: key.wbs_id,
            name: row.string(c.task_name),
            task_code: row.string(c.task_code),
            activity_type: activity_type_from_xer(row.str(c.task_type)),
            completed: row.str(c.status_code) == Some("TK_Complete"),
            in_progress: row.str(c.status_code) == Some("TK_Active"),
            clndr_id: row.i32(c.clndr_id),
            target_drtn_hr_cnt: row.f64(c.target_drtn_hr_cnt),
            remain_drtn_hr_cnt: row.f64(c.remain_drtn_hr_cnt),
            at_completion_drtn_hr_cnt: None,
            actual_drtn_hr_cnt: None,
            duration_pct_complete: None,
            percent_complete_type: percent_complete_type_from_xer(row.str(c.complete_pct_type)),
            phys_complete_pct: row.f64(c.phys_complete_pct),
            units_pct_complete: None,
            pct_complete: None,
            act_start_date: row.datetime(c.act_start_date),
            act_end_date: row.datetime(c.act_end_date),
            suspend_date: row.datetime(c.suspend_date),
            resume_date: row.datetime(c.resume_date),
            restart_date: row.datetime(c.restart_date),
            reend_date: row.datetime(c.reend_date),
            target_start_date: row.datetime(c.target_start_date),
            target_end_date: row.datetime(c.target_end_date),
            early_start_date: row.datetime(c.early_start_date),
            early_end_date: row.datetime(c.early_end_date),
            late_start_date: row.datetime(c.late_start_date),
            late_end_date: row.datetime(c.late_end_date),
            start_date: None,
            finish_date: None,
            // Only needed to calculate float, which an XER file has.
            expect_end_date: None,
            external_early_start_date: row.datetime(c.external_early_start_date),
            external_late_end_date: row.datetime(c.external_late_end_date),
            cstr_type: constraint_type_from_xer(row.str(c.cstr_type)),
            cstr_date: row.datetime(c.cstr_date),
            cstr_type2: row
                .str(c.cstr_type2)
                .map(|code| constraint_type_from_xer(Some(code))),
            cstr_date2: row.datetime(c.cstr_date2),
            total_float_hr_cnt: row.f64(c.total_float_hr_cnt),
            free_float_hr_cnt: row.f64(c.free_float_hr_cnt),
            calculated_float: None,
            driving_path: row.flag(c.driving_path_flag),
            act_work_qty: row.f64(c.act_work_qty),
            act_equip_qty: row.f64(c.act_equip_qty),
            remain_work_qty: row.f64(c.remain_work_qty),
            remain_equip_qty: row.f64(c.remain_equip_qty),
            target_work_qty: row.f64(c.target_work_qty),
            target_equip_qty: row.f64(c.target_equip_qty),
        }
    }
}

/// What the rows of a table that is not read are, for the tables that add
/// something to an activity, resource or project. Table names and meanings
/// are from Oracle's XER import/export data map. Tables of definitions, such
/// as the codes that could be assigned, are not listed: the file has them
/// whether anything uses them or not.
fn unread_table(name: &str) -> Option<&'static str> {
    match name {
        "taskactv" => Some("activity code assignments"),
        "projpcat" => Some("project code assignments"),
        "rsrcrcat" => Some("resource code assignments"),
        "udfvalue" => Some("user field values"),
        "taskmemo" | "wbsmemo" => Some("notebook entries"),
        "taskproc" => Some("steps"),
        "projcost" => Some("expenses"),
        "taskdoc" => Some("document links"),
        "prorisk" => Some("risks"),
        "projissu" => Some("issues"),
        "taskfin" | "trsrcfin" => Some("past period actuals"),
        "wbsstep" => Some("WBS milestones"),
        _ => None,
    }
}

/// Tables this reader consumes; every other `%T` section is skipped
/// wholesale, mirroring XerFile's required-tables filter.
const REQUIRED_TABLES: &[&str] = &[
    "project",
    "calendar",
    "projwbs",
    "task",
    "taskpred",
    "rsrc",
    "rsrcrate",
    "taskrsrc",
    "currtype",
    "schedoptions",
];

/// Split the first `limit` fields of a line into `fields` on tabs,
/// honouring XER's quoting rules, ported from org.mpxj.common.Tokenizer: a
/// `"` opens a quoted section only at the start of a field; inside it `""`
/// is a literal quote and a tab does not split.
fn split_fields<'a>(line: &'a str, limit: usize, fields: &mut Vec<Cow<'a, str>>) {
    fields.clear();
    let mut start = 0;
    while fields.len() < limit {
        let text = &line[start..];
        if text.starts_with('"') {
            let (field, rest) = quoted_field(text);
            fields.push(field);
            let Some(rest) = rest else { return };
            start = line.len() - rest.len();
            continue;
        }
        let Some(length) = find_tab(text.as_bytes()) else {
            fields.push(Cow::Borrowed(text));
            return;
        };
        fields.push(Cow::Borrowed(&text[..length]));
        start += length + 1;
    }
}

/// Position of the first tab, looking at eight bytes at a time.
fn find_tab(text: &[u8]) -> Option<usize> {
    const ONES: u64 = u64::from_le_bytes([1; 8]);
    const HIGH: u64 = u64::from_le_bytes([0x80; 8]);
    let (words, rest) = text.as_chunks::<8>();
    for (i, word) in words.iter().enumerate() {
        // A tab becomes a zero byte, and the lowest zero byte is the lowest
        // one whose high bit is set here.
        let word = u64::from_le_bytes(*word) ^ (ONES * u64::from(b'\t'));
        let tabs = word.wrapping_sub(ONES) & !word & HIGH;
        if tabs != 0 {
            return Some(i * 8 + tabs.trailing_zeros() as usize / 8);
        }
    }
    let tab = rest.iter().position(|&b| b == b'\t')?;
    Some(words.len() * 8 + tab)
}

/// Split the field at the start of `text`, which begins with a `"`, from
/// what follows the next tab, if there is one.
fn quoted_field(text: &str) -> (Cow<'_, str>, Option<&str>) {
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.char_indices().peekable();

    while let Some((index, c)) = chars.next() {
        match c {
            '"' if quoted => {
                if chars.next_if(|&(_, next)| next == '"').is_some() {
                    field.push('"');
                } else {
                    quoted = false;
                }
            }
            '"' if field.is_empty() => quoted = true,
            '\t' if !quoted => return (Cow::Owned(field), Some(&text[index + 1..])),
            _ => field.push(c),
        }
    }
    (Cow::Owned(field), None)
}

/// Decode a `clndr_data` structured-text blob into the calendar's day and
/// exception tables. Ported from TableContextReader.processCalendar and
/// friends. Day records are named "1" (Sunday) through "7" (Saturday);
/// exceptions carry `d` = days since 1899-12-30.
///
/// Returns false when the data has something that could not be read, which
/// leaves the calendar with fewer working times or exceptions than P6 has,
/// or with the default week.
fn apply_calendar_data(
    calendar: &mut P6Calendar,
    clndr_data: &str,
) -> Result<bool, structured_text::TooDeep> {
    let root = structured_text::parse(clndr_data)?;
    let mut all_read = !root.malformed;

    // The outer record is usually named CalendarData, but some files leave
    // the name out: `(0||()(`. MPXJ never looks at it: it asks the outer
    // record, whatever it is, for DaysOfWeek and Exceptions. Lists at the
    // top level, with no outer record, are accepted too.
    let records = || std::iter::once(&root).chain(&root.children);
    let Some(base) = records()
        .find(|r| r.child("DaysOfWeek").is_some())
        .or_else(|| records().find(|r| r.child("Exceptions").is_some()))
        .or(root.children.first())
    else {
        return Ok(all_read);
    };

    let days_of_week = base.child("DaysOfWeek");
    let exceptions = base.child("Exceptions");

    // A list under another name, under none, or given twice is lost, and so
    // are exceptions in a record other than the one chosen. VIEW is a
    // display setting. Having no list of days is normal: P6 then has its
    // default week.
    let is_list = |r: &&StructuredTextRecord| !r.children.is_empty();
    let is_read = |r: &StructuredTextRecord| {
        [days_of_week, exceptions]
            .into_iter()
            .flatten()
            .any(|read| std::ptr::eq(read, r))
    };
    all_read &= !base
        .children
        .iter()
        .filter(is_list)
        .any(|r| !is_read(r) && r.record_name.as_deref() != Some("VIEW"));
    all_read &= !records()
        .filter_map(|r| r.child("Exceptions"))
        .filter(is_list)
        .any(|r| !is_read(r));

    if let Some(days) = days_of_week {
        for day in &days.children {
            let Some(index) = day
                .record_name
                .as_deref()
                .and_then(|n| n.parse::<usize>().ok())
                .filter(|n| (1..=7).contains(n))
            else {
                all_read = false;
                continue;
            };
            let slot = &mut calendar.days[index - 1];
            slot.present = true;
            slot.ranges = hour_ranges(&day.children, &mut all_read);
        }
        // Days absent from the data are explicitly non-working in P6,
        // matching MPXJ's pass over all seven days.
        for slot in &mut calendar.days {
            if !slot.present {
                slot.present = true;
                slot.ranges = Vec::new();
            }
        }
    }

    if let Some(exceptions) = exceptions {
        for exception in &exceptions.children {
            let date = exception
                .attribute("d")
                .and_then(|d| d.parse::<i64>().ok())
                .and_then(exception_date);
            let Some(date) = date else {
                all_read = false;
                continue;
            };
            calendar.exceptions.push(P6CalendarException {
                date,
                ranges: hour_ranges(&exception.children, &mut all_read),
            });
        }
    }
    Ok(all_read)
}

/// Calendar exception date from its day number, or `None` outside the
/// supported year range (see [`super::date_in_range`]).
fn exception_date(days_from_epoch: i64) -> Option<MppDate> {
    // Rule out day numbers far outside the range before any date
    // arithmetic.
    if days_from_epoch.unsigned_abs() > 4_000_000 {
        return None;
    }
    let date = EXCEPTION_EPOCH.plus_days(days_from_epoch);
    date_in_range(date).then_some(date)
}

/// Extract (start, end) second-of-day ranges from hour records with `s`
/// and `f` attributes. Incomplete or unparseable records are skipped,
/// matching MPXJ's lenient calendar handling, and clear `all_read` unless
/// they have no times at all.
fn hour_ranges(records: &[StructuredTextRecord], all_read: &mut bool) -> Vec<(u32, u32)> {
    let mut ranges = Vec::with_capacity(records.len());
    for record in records {
        let start = record.attribute("s").unwrap_or_default();
        let finish = record.attribute("f").unwrap_or_default();
        if start.is_empty() && finish.is_empty() {
            continue;
        }
        match (parse_calendar_time(start), parse_calendar_time(finish)) {
            // A finish of 00:00 means end-of-day.
            (Some(start), Some(0)) => ranges.push((start, 24 * 3600)),
            (Some(start), Some(finish)) => ranges.push((start, finish)),
            _ => *all_read = false,
        }
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_xer() -> String {
        let mut s = String::new();
        s.push_str("ERMHDR\t19.12\t2023-04-17\tProject\tadmin\tAdmin\tdbxDatabaseNoName\tProject Management\tUSD\r\n");
        s.push_str("%T\tCURRTYPE\r\n");
        s.push_str("%F\tcurr_id\tdecimal_digit_cnt\tcurr_symbol\tdecimal_symbol\tdigit_group_symbol\tcurr_short_name\r\n");
        s.push_str("%R\t1\t2\t$\t.\t,\tUSD\r\n");
        s.push_str("%T\tCALENDAR\r\n");
        s.push_str("%F\tclndr_id\tdefault_flag\tclndr_name\tbase_clndr_id\tclndr_data\tday_hr_cnt\tweek_hr_cnt\tmonth_hr_cnt\r\n");
        s.push_str("%R\t500\tY\tStandard 5 Day\t\t(0||CalendarData()((0||DaysOfWeek()((0||1()())(0||2()((0||0(s|08:00|f|16:00)())))(0||3()((0||0(s|08:00|f|16:00)())))(0||4()((0||0(s|08:00|f|16:00)())))(0||5()((0||0(s|08:00|f|16:00)())))(0||6()((0||0(s|08:00|f|16:00)())))(0||7()())))(0||Exceptions()((0||0(d|45292)())))))\t8\t40\t172\r\n");
        s.push_str("%T\tPROJECT\r\n");
        s.push_str("%F\tproj_id\tproj_short_name\texport_flag\tlast_recalc_date\tplan_start_date\tscd_end_date\tcritical_drtn_hr_cnt\tcritical_path_type\tclndr_id\tname_sep_char\r\n");
        s.push_str("%R\t100\tPRJ1\tY\t2023-04-20 08:00\t2023-04-17 08:00\t2023-06-30 16:00\t0\tCT_TotFloat\t500\t.\r\n");
        s.push_str("%T\tPROJWBS\r\n");
        s.push_str("%F\twbs_id\tparent_wbs_id\tproj_id\twbs_name\twbs_short_name\tseq_num\r\n");
        s.push_str("%R\t1000\t\t100\tSample Project\tPRJ1\t1\r\n");
        s.push_str("%R\t1001\t1000\t100\tPhase One\tP1\t1\r\n");
        s.push_str("%T\tTASK\r\n");
        s.push_str("%F\ttask_id\tproj_id\twbs_id\ttask_name\ttask_code\ttask_type\tstatus_code\tclndr_id\ttarget_drtn_hr_cnt\tremain_drtn_hr_cnt\tact_start_date\tact_end_date\ttarget_start_date\ttarget_end_date\tearly_start_date\tearly_end_date\tlate_start_date\tlate_end_date\tcstr_type\tcstr_date\ttotal_float_hr_cnt\tfree_float_hr_cnt\tdriving_path_flag\tact_work_qty\tremain_work_qty\ttarget_work_qty\trestart_date\treend_date\r\n");
        s.push_str("%R\t2000\t100\t1001\tDig foundations\tA1000\tTT_Task\tTK_Active\t500\t40\t16\t2023-04-17 08:00\t\t2023-04-17 08:00\t2023-04-21 16:00\t2023-04-17 08:00\t2023-04-21 16:00\t2023-04-17 08:00\t2023-04-21 16:00\t\t\t0\t0\tY\t24\t16\t40\t2023-04-20 08:00\t2023-04-21 16:00\r\n");
        s.push_str("%R\t2001\t100\t1001\tProject complete\tA1010\tTT_FinMile\tTK_NotStart\t500\t0\t0\t\t\t\t2023-04-21 16:00\t\t2023-04-21 16:00\t\t2023-04-21 16:00\tCS_MEO\t2023-04-21 16:00\t8\t8\tN\t\t\t\t\t\r\n");
        s.push_str("%T\tTASKPRED\r\n");
        s.push_str("%F\ttask_pred_id\ttask_id\tpred_task_id\tpred_type\tlag_hr_cnt\r\n");
        s.push_str("%R\t3000\t2001\t2000\tPR_FS\t0\r\n");
        s.push_str("%T\tRSRC\r\n");
        s.push_str("%F\trsrc_id\trsrc_name\trsrc_short_name\temail_addr\trsrc_type\tclndr_id\r\n");
        s.push_str("%R\t4000\tExcavator Crew\tEXC\tcrew@example.com\tRT_Labor\t500\r\n");
        s.push_str("%T\tRSRCRATE\r\n");
        s.push_str("%F\trsrcrate_id\trsrc_id\tstart_date\tcost_per_qty\tmax_qty_per_hr\r\n");
        s.push_str("%R\t4500\t4000\t2023-01-01 00:00\t95.5\t1\r\n");
        s.push_str("%T\tTASKRSRC\r\n");
        s.push_str("%F\ttaskrsrc_id\ttask_id\trsrc_id\ttarget_qty\tremain_qty\tact_reg_qty\tact_ot_qty\ttarget_cost\tremain_cost\tact_reg_cost\tact_ot_cost\ttarget_qty_per_hr\ttarget_start_date\ttarget_end_date\tact_start_date\r\n");
        s.push_str("%R\t5000\t2000\t4000\t40\t16\t24\t0\t3820\t1528\t2292\t0\t1\t2023-04-17 08:00\t2023-04-21 16:00\t2023-04-17 08:00\r\n");
        s.push_str("%E\r\n");
        s
    }

    #[test]
    fn parses_the_sample_end_to_end() {
        let project = read_xer_bytes(sample_xer().as_bytes()).expect("parse");

        // Properties.
        let p = &project.properties;
        assert_eq!(p.title.as_deref(), Some("Sample Project"));
        assert_eq!(p.status_date.unwrap().to_string(), "2023-04-20T08:00:00");
        assert_eq!(p.minutes_per_day, 480);
        assert_eq!(p.minutes_per_week, 2400);
        assert_eq!(p.currency_code.as_deref(), Some("USD"));
        assert_eq!(p.currency_symbol.as_deref(), Some("$"));
        assert_eq!(p.default_calendar_name.as_deref(), Some("Standard 5 Day"));

        // Task tree: 2 WBS summaries + 2 activities in outline order.
        assert_eq!(project.tasks.len(), 4);
        let root = &project.tasks[0];
        assert!(root.summary);
        assert_eq!(root.name.as_deref(), Some("Sample Project"));
        assert_eq!(root.outline_level, 1);
        assert_eq!(root.id, 0);

        let phase = &project.tasks[1];
        assert!(phase.summary);
        assert_eq!(phase.parent_task_unique_id, Some(1000));
        assert_eq!(phase.wbs.as_deref(), Some("PRJ1.P1"));

        let dig = &project.tasks[2];
        assert_eq!(dig.unique_id, 2000);
        assert_eq!(dig.name.as_deref(), Some("Dig foundations"));
        assert!(!dig.summary);
        assert_eq!(dig.outline_level, 3);
        assert_eq!(dig.wbs.as_deref(), Some("PRJ1.P1"));
        assert_eq!(dig.actual_start.unwrap().to_string(), "2023-04-17T08:00:00");
        // Duration % complete: (40 - 16) * 100 / 40 = 60.
        assert!((dig.percent_complete - 60.0).abs() < 1e-9);
        // Three days to the data date, and 16h to go.
        assert!((dig.actual_duration.unwrap().value - 24.0).abs() < 1e-9);
        assert!((dig.duration.unwrap().value - 40.0).abs() < 1e-9);
        // Work: 24 actual + 16 remaining.
        assert!((dig.work.unwrap().value - 40.0).abs() < 1e-9);
        // Slack: started, not finished -> start slack 0, finish = total.
        assert_eq!(dig.start_slack.unwrap().value, 0.0);
        assert_eq!(dig.total_slack.unwrap().value, 0.0);
        assert!(dig.critical);
        // Baseline from planned values.
        assert_eq!(
            dig.baseline.start.unwrap().to_string(),
            "2023-04-17T08:00:00"
        );
        assert!((dig.baseline.duration.unwrap().value - 40.0).abs() < 1e-9);
        // Costs rolled up from the assignment: 2292 actual + 1528 remaining.
        assert!((dig.cost.unwrap() - 3820.0).abs() < 1e-9);
        assert!((dig.actual_cost.unwrap() - 2292.0).abs() < 1e-9);
        assert!((dig.baseline.cost.unwrap() - 3820.0).abs() < 1e-9);

        let milestone = &project.tasks[3];
        assert_eq!(milestone.unique_id, 2001);
        assert!(milestone.milestone);
        assert!(!milestone.critical); // 8h float > 0h limit
        assert_eq!(
            milestone.constraint_type,
            crate::model::ConstraintType::FinishOn
        );
        // Finish milestone: start mirrors finish.
        assert_eq!(milestone.start.unwrap().to_string(), "2023-04-21T16:00:00");
        assert_eq!(milestone.start, milestone.finish);
        // Predecessor list.
        assert_eq!(milestone.predecessors.len(), 1);
        let rel = &milestone.predecessors[0];
        assert_eq!(rel.predecessor_task_unique_id, 2000);
        assert_eq!(rel.successor_task_unique_id, 2001);
        assert_eq!(rel.relation_type, crate::model::RelationType::FinishStart);

        // Summary rollup.
        assert_eq!(phase.start, dig.start.min(milestone.start));
        assert_eq!(phase.finish.unwrap().to_string(), "2023-04-21T16:00:00");
        assert!((phase.cost.unwrap() - 3820.0).abs() < 1e-9);

        // Resource with its latest rate.
        assert_eq!(project.resources.len(), 1);
        let rsrc = &project.resources[0];
        assert_eq!(rsrc.name.as_deref(), Some("Excavator Crew"));
        assert!((rsrc.standard_rate_per_hour - 95.5).abs() < 1e-9);
        assert!((rsrc.max_units - 100.0).abs() < 1e-9);

        // Assignment.
        assert_eq!(project.assignments.len(), 1);
        let a = &project.assignments[0];
        assert_eq!(a.task_unique_id, 2000);
        assert_eq!(a.resource_unique_id, Some(4000));
        assert!((a.work.unwrap().value - 40.0).abs() < 1e-9);
        assert!((a.units - 100.0).abs() < 1e-9);
        assert!((a.cost.unwrap() - 3820.0).abs() < 1e-9);

        // Calendar decoded from clndr_data.
        assert_eq!(project.calendars.len(), 1);
        let cal = &project.calendars[0];
        assert_eq!(cal.unique_id, 500);
        let monday = cal.days[1].as_ref().unwrap();
        assert!(monday.working);
        assert_eq!(monday.ranges[0].start_seconds, 8 * 3600);
        assert_eq!(monday.ranges[0].end_seconds, 16 * 3600);
        let sunday = cal.days[0].as_ref().unwrap();
        assert!(!sunday.working);
        // Exception: 45292 days after 1899-12-30 = 2024-01-01, non-working.
        assert_eq!(cal.exceptions.len(), 1);
        assert_eq!(
            cal.exceptions[0].from_date.unwrap().to_string(),
            "2024-01-01"
        );
        assert!(!cal.exceptions[0].working);
    }

    #[test]
    fn longest_path_setting_uses_the_driving_path_flag() {
        // The first activity is on the driving path, the milestone is not.
        // Each has the float that says the opposite.
        let sample = sample_xer()
            .replace("\t0\t0\tY\t24\t", "\t80\t80\tY\t24\t")
            .replace("\t8\t8\tN\t", "\t-8\t0\tN\t");
        for code in ["CT_DrivPath", "CT_Drivpath", "CT_DRIVPATH"] {
            let xer = sample.replace("CT_TotFloat", code);
            let project = read_xer_bytes(xer.as_bytes()).expect("parse");
            assert!(project.tasks[2].critical, "{code}");
            assert!(!project.tasks[3].critical, "{code}");
        }
        let by_float = read_xer_bytes(sample.as_bytes()).expect("parse");
        assert!(!by_float.tasks[2].critical);
        assert!(by_float.tasks[3].critical);
    }

    #[test]
    fn non_xer_input_is_rejected() {
        let err = read_xer_bytes(b"this is not an XER file").unwrap_err();
        assert!(matches!(
            err,
            MppError::Corrupt(_) | MppError::UnsupportedVersion { .. }
        ));
    }

    #[test]
    fn quoted_fields_with_tabs_and_escaped_quotes() {
        let mut fields = Vec::new();
        split_fields(
            "%R\t1\t\"has\ttab\"\t\"say \"\"hi\"\"\"\tplain",
            usize::MAX,
            &mut fields,
        );
        assert_eq!(fields[2], "has\ttab");
        assert_eq!(fields[3], "say \"hi\"");
        assert_eq!(fields[4], "plain");
        split_fields("%R\t1\t2\t3", 2, &mut fields);
        assert_eq!(fields, ["%R", "1"]);
    }

    #[test]
    fn plain_numbers_have_the_value_str_parse_gives() {
        for text in [
            "0",
            "-0",
            "7",
            "40.00",
            "-12.5",
            "0.1",
            "1234.56789",
            "999999999999999",
            "0.00000000000001",
            "12345678.9012345",
        ] {
            let expected: f64 = text.parse().unwrap();
            let value = plain_number(text).expect(text);
            assert_eq!(value.to_bits(), expected.to_bits(), "{text}");
        }
        for text in [
            "",
            "-",
            ".",
            "5.",
            ".5",
            "-.5",
            "1.2.3",
            "+1",
            "1e3",
            "1,000",
            "NaN",
            "--1",
            "1234567890123456",
            "1 2",
        ] {
            assert_eq!(plain_number(text), None, "{text}");
        }
    }

    #[test]
    fn cp1252_fallback_decodes_high_bytes() {
        // 0x93/0x94 are curly quotes in CP1252 and invalid UTF-8 alone.
        let bytes = [0x93u8, b'x', 0x94];
        let decoded = decode(&bytes);
        assert_eq!(decoded, "\u{201C}x\u{201D}");
    }

    #[test]
    fn export_flag_selects_the_exported_project() {
        // Two projects; the second is flagged for export.
        let mut s = String::new();
        s.push_str("ERMHDR\t19.12\t2023-04-17\tProject\tadmin\tAdmin\tdb\tPM\tUSD\r\n");
        s.push_str("%T\tPROJECT\r\n");
        s.push_str("%F\tproj_id\tproj_short_name\texport_flag\r\n");
        s.push_str("%R\t1\tOTHER\tN\r\n");
        s.push_str("%R\t2\tMAIN\tY\r\n");
        s.push_str("%T\tPROJWBS\r\n");
        s.push_str("%F\twbs_id\tparent_wbs_id\tproj_id\twbs_name\twbs_short_name\tseq_num\r\n");
        s.push_str("%R\t10\t\t1\tOther Root\tOTHER\t1\r\n");
        s.push_str("%R\t20\t\t2\tMain Root\tMAIN\t1\r\n");
        s.push_str("%E\r\n");
        let project = read_xer_bytes(s.as_bytes()).expect("parse");
        assert_eq!(project.properties.title.as_deref(), Some("Main Root"));
        assert_eq!(project.tasks.len(), 1);
    }

    /// The sample with its RSRCRATE table replaced by `rows`, each
    /// `(start_date, shift_period_id, cost_per_qty, max_qty_per_hr)`.
    fn sample_with_rates(rows: &[(&str, &str, &str, &str)]) -> String {
        let original = "%F\trsrcrate_id\trsrc_id\tstart_date\tcost_per_qty\tmax_qty_per_hr\r\n\
                        %R\t4500\t4000\t2023-01-01 00:00\t95.5\t1\r\n";
        let mut table = String::from(
            "%F\trsrcrate_id\trsrc_id\tstart_date\tshift_period_id\tcost_per_qty\tmax_qty_per_hr\r\n",
        );
        for (i, (start, shift, rate, max)) in rows.iter().enumerate() {
            table.push_str(&format!(
                "%R\t{}\t4000\t{start}\t{shift}\t{rate}\t{max}\r\n",
                4500 + i
            ));
        }
        let xer = sample_xer();
        assert!(xer.contains(original));
        xer.replace(original, &table)
    }

    #[test]
    fn xer_shift_period_rates_same_start() {
        // One resource, two shift periods, same start date, different
        // rates. The later row wins: 120. MPXJ groups the rows in a hash
        // map keyed by shift period ID, so its pick follows hash order, not
        // file or ID order: for IDs 1 and 2 it reports 80 (see the comment
        // on the rate table).
        let xer = sample_with_rates(&[
            ("2023-01-01 00:00", "1", "80", "1"),
            ("2023-01-01 00:00", "2", "120", "0.5"),
        ]);
        let project = read_xer_bytes(xer.as_bytes()).expect("parse");
        let rsrc = &project.resources[0];
        assert!((rsrc.standard_rate_per_hour - 120.0).abs() < 1e-9);
        assert!((rsrc.max_units - 50.0).abs() < 1e-9);
    }

    #[test]
    fn xer_future_dated_rate() {
        // A rate starting far in the future is reported now: the latest
        // start date wins, independent of the date the file is read.
        let xer = sample_with_rates(&[
            ("2099-01-01 00:00", "", "150", "2"),
            ("2023-01-01 00:00", "", "95.5", "1"),
        ]);
        let project = read_xer_bytes(xer.as_bytes()).expect("parse");
        let rsrc = &project.resources[0];
        assert!((rsrc.standard_rate_per_hour - 150.0).abs() < 1e-9);
        assert!((rsrc.max_units - 200.0).abs() < 1e-9);
    }
}
