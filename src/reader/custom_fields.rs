//! Ported from MPXJ: src/main/java/org/mpxj/mpp/CustomFieldReader14.java,
//! CustomFieldValueReader.java, CustomFieldValueReader14.java,
//! VarDataFieldReader.java and its String/Double/Timestamp subclasses,
//! FieldMap.java (`FieldItem.readVarData`, `readFixedData`,
//! `getCustomFieldDurationValue`), FieldMap14.java (default locations),
//! MPP14Reader.java (`processCustomFields`,
//! `getCustomFieldOutlineCodeValue`, the `*_TASK_META_DATA_BIT_FLAGS`
//! tables) and common/MPPTaskField.java (field IDs).
//! Copyright (c) Packwood Software, Jon Iles.
//! Licensed under the GNU Lesser General Public License, version 2.1 or later.
//!
//! Task custom fields: Text1-30, Start1-10, Finish1-10, Number1-20,
//! Date1-10, Duration1-10, Cost1-10, Flag1-20 and Outline Code1-10, with
//! the alias the user gave each field. Enterprise custom fields are not
//! read.
//!
//! - Values live in the task's var data (or, if the file's field map says
//!   so, its fixed data), located through the field map like every other
//!   task field.
//! - A Text, Number or Date value picked from a lookup table is stored as
//!   a reference to the table value (marker 0x0701 or 0x0401, then the
//!   value's unique ID and GUID). Lookup table values and outline code
//!   values share one project-wide table, the `TBkndOutlCode` storage.
//! - Outline codes store a reference to a value in that table; each value
//!   names its parent, and the field shows the path from the root.
//! - Flags are bits in the task's FixedMeta record, at hardcoded
//!   per-version positions (the field map does not locate them).
//! - Aliases are under Props key `CUSTOM_FIELDS` in `TBkndTask/Props`.

use std::borrow::Cow;
use std::cell::Cell;

use super::field_map::{FieldMap, Location};
use crate::container::fixed_data::FixedData;
use crate::container::fixed_meta::FixedMeta;
use crate::container::props::Props;
use crate::container::var2_data::{EntityVars, Var2Data};
use crate::container::var_meta::VarMeta;
use crate::container::SliceContainer;
use crate::error::{MppError, MppResult};
use crate::model::{CustomField, CustomFieldValue};
use crate::util::{
    get_date, get_double, get_duration_time_units, get_guid, get_int, get_short, get_timestamp,
    get_unicode_string, DurationScale, MppDateTime, TimeUnit,
};

/// Class prefix of a task field ID (`MPPTaskField.TASK_FIELD_BASE`); the
/// low 16 bits are the legacy field ID.
const TASK_FIELD_BASE: i32 = 0x0B40_0000;

/// `PropsKey.CUSTOM_FIELDS`.
const CUSTOM_FIELDS: i32 = 71303169;

/// Var-data type of a value's data in `TBkndOutlCode`
/// (`CustomFieldValueReader.VALUE_LIST_VALUE`, MPP14Reader's
/// `OUTLINECODE_DATA`).
const VALUE_LIST_VALUE: i32 = 22;

/// Markers of a var-data value that refers to a lookup table value
/// (`VarDataFieldReader`).
const VALUE_LIST_WITH_ID_MASK: i32 = 0x0701;
const VALUE_LIST_WITHOUT_ID_MASK: i32 = 0x0401;

/// An outline code value refers to the shared table when its marker's
/// high byte is this (`MPP14Reader.VALUE_LIST_MASK`).
const OUTLINE_CODE_LIST_MASK: i32 = 0x0700;

/// Var data this long holds text, not a date or duration
/// (`TimestampVarDataFieldReader`, `getCustomFieldDurationValue`).
const TEXT_VALUE_LENGTH: usize = 512;

/// The longest outline code path followed, in levels. MPXJ recurses
/// without a limit; this keeps a cyclic parent chain finite.
const MAX_CODE_LEVELS: usize = 64;

/// Bytes of custom field text a file may produce for each byte of its own
/// size, and on top of that whatever its size.
///
/// One alias, lookup table value or outline code level is stored once but
/// repeated by every value that uses it. This keeps the output, and the
/// memory it takes, in proportion to the file. No file in the MPXJ corpus
/// has more than 0.01 bytes per byte.
const TEXT_PER_FILE_BYTE: usize = 16;
const TEXT_ALLOWANCE: usize = 1024 * 1024;

/// Counts the custom field text read from one file: every alias and every
/// text or outline code value.
struct TextBudget {
    used: Cell<usize>,
    limit: usize,
}

impl TextBudget {
    fn for_file(len: usize) -> TextBudget {
        TextBudget {
            used: Cell::new(0),
            limit: len
                .saturating_mul(TEXT_PER_FILE_BYTE)
                .saturating_add(TEXT_ALLOWANCE),
        }
    }

    /// Refuse `bytes` more of text if they are over the limit, without
    /// counting them.
    fn check(&self, bytes: usize) -> MppResult<usize> {
        match self.used.get().checked_add(bytes) {
            Some(total) if total <= self.limit => Ok(total),
            _ => Err(MppError::OutputTooLarge {
                context: "custom field text",
                limit: self.limit,
            }),
        }
    }

    fn charge(&self, bytes: usize) -> MppResult<()> {
        self.used.set(self.check(bytes)?);
        Ok(())
    }
}

/// `MPPUtility.getShort`, which is unsigned.
fn get_unsigned_short(data: &[u8], offset: usize) -> i32 {
    get_short(data, offset) & 0xFFFF
}

/// Value types of a lookup table value (`CustomFieldValueDataType`).
mod value_type {
    pub const DATE: i32 = 4;
    pub const DURATION: i32 = 6;
    pub const COST: i32 = 9;
    pub const NUMBER: i32 = 15;
    pub const FINISH_DATE: i32 = 27;
}

/// How a group of fields is stored and reported.
#[derive(Clone, Copy)]
enum Kind {
    Text,
    Date,
    Number,
    Duration,
    Cost,
}

/// Legacy field IDs (`MPPTaskField`), which are also the default var-data
/// keys (`FieldMap14.getDefaultTaskData`).
mod id {
    pub const TEXT: [i32; 30] = [
        51, 54, 57, 60, 63, 66, 67, 68, 69, 70, 317, 318, 319, 320, 321, 322, 323, 324, 325, 326,
        327, 328, 329, 330, 331, 332, 333, 334, 335, 336,
    ];
    pub const START: [i32; 10] = [52, 55, 58, 61, 64, 282, 284, 286, 288, 290];
    pub const FINISH: [i32; 10] = [53, 56, 59, 62, 65, 283, 285, 287, 289, 291];
    pub const NUMBER: [i32; 20] = [
        87, 88, 89, 90, 91, 302, 303, 304, 305, 306, 307, 308, 309, 310, 311, 312, 313, 314, 315,
        316,
    ];
    pub const DATE: [i32; 10] = [265, 266, 267, 268, 269, 270, 271, 272, 273, 274];
    pub const DURATION: [i32; 10] = [103, 104, 105, 275, 276, 277, 278, 279, 280, 281];
    pub const DURATION_UNITS: [i32; 10] = [183, 184, 185, 337, 338, 339, 340, 341, 342, 343];
    pub const COST: [i32; 10] = [106, 107, 108, 258, 259, 260, 261, 262, 263, 264];
    /// Used only for aliases: flag values are bits in the meta data.
    pub const FLAG: [i32; 20] = [
        72, 73, 74, 75, 76, 77, 78, 79, 80, 81, 292, 293, 294, 295, 296, 297, 298, 299, 300, 301,
    ];
    /// `OUTLINE_CODEn`, which carries the alias; the value is under
    /// `OUTLINE_CODEn_INDEX`, the next ID.
    pub const OUTLINE_CODE: [i32; 10] = [416, 418, 420, 422, 424, 426, 428, 430, 432, 434];
}

/// The groups of value fields, in output order: (name prefix, kind, IDs).
const GROUPS: [(&str, Kind, &[i32]); 7] = [
    ("Text", Kind::Text, &id::TEXT),
    ("Start", Kind::Date, &id::START),
    ("Finish", Kind::Date, &id::FINISH),
    ("Number", Kind::Number, &id::NUMBER),
    ("Date", Kind::Date, &id::DATE),
    ("Duration", Kind::Duration, &id::DURATION),
    ("Cost", Kind::Cost, &id::COST),
];

/// Every legacy ID [`TaskCustomFields::new`] looks up in the field map.
pub(super) fn wanted() -> Vec<i32> {
    let mut ids: Vec<i32> = GROUPS.iter().flat_map(|g| g.2.iter().copied()).collect();
    ids.extend(id::DURATION_UNITS);
    ids.extend(id::OUTLINE_CODE.iter().map(|i| i + 1));
    ids
}

/// One field to read, with its location resolved through the field map.
struct FieldSpec {
    name: String,
    alias: Option<String>,
    kind: Kind,
    location: Location,
    /// The companion units field, for a Duration field.
    units: Option<Location>,
}

/// One named field with no value location of its own (a flag or an
/// outline code).
struct Named {
    name: String,
    alias: Option<String>,
}

/// Reads the custom fields of every task in one file.
pub(super) struct TaskCustomFields<'a> {
    fields: Vec<FieldSpec>,
    /// Flag1-20: name, and (FixedMeta offset, mask).
    flags: Vec<(Named, (usize, i32))>,
    /// Outline Code1-10: name, and where its value reference is.
    outline_codes: Vec<(Named, Location)>,
    values: ValueTable<'a>,
    budget: TextBudget,
    scale: DurationScale,
}

impl<'a> TaskCustomFields<'a> {
    /// Reads the aliases and the shared value table. Neither is required:
    /// when one is missing or unreadable, fields have no alias, or values
    /// that refer to the table are left out. Fails only if the aliases are
    /// over the file's text limit.
    pub fn new(
        container: &mut SliceContainer<'a>,
        project_dir: &str,
        field_map: &FieldMap,
        application_version: u32,
        scale: DurationScale,
    ) -> MppResult<TaskCustomFields<'a>> {
        let budget = TextBudget::for_file(container.len());
        let task_props = format!("{project_dir}/TBkndTask/Props");
        let aliases = if container.stream_exists(&task_props) {
            container
                .stream(&task_props)
                .ok()
                .and_then(|bytes| {
                    Props::parse(&bytes)
                        .byte_array(CUSTOM_FIELDS)
                        .map(|data| parse_aliases(data, &budget))
                })
                .transpose()?
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let alias = |legacy_id: i32| -> Option<String> {
            aliases
                .binary_search_by_key(&legacy_id, |e| e.0)
                .ok()
                .map(|i| aliases[i].1.clone())
        };

        let mut fields = Vec::new();
        for (prefix, kind, ids) in GROUPS {
            for (i, &legacy_id) in ids.iter().enumerate() {
                let units = matches!(kind, Kind::Duration).then(|| {
                    let units_id = id::DURATION_UNITS[i];
                    field_map.location(units_id, Location::Var { key: units_id })
                });
                fields.push(FieldSpec {
                    name: format!("{prefix}{}", i + 1),
                    alias: alias(legacy_id),
                    kind,
                    location: field_map.location(legacy_id, Location::Var { key: legacy_id }),
                    units,
                });
            }
        }

        let flags = id::FLAG
            .iter()
            .zip(flag_bits(application_version))
            .enumerate()
            .map(|(i, (&legacy_id, bit))| {
                let named = Named {
                    name: format!("Flag{}", i + 1),
                    alias: alias(legacy_id),
                };
                (named, bit)
            })
            .collect();

        let outline_codes = id::OUTLINE_CODE
            .iter()
            .enumerate()
            .map(|(i, &legacy_id)| {
                let index_id = legacy_id + 1;
                let named = Named {
                    name: format!("Outline Code{}", i + 1),
                    alias: alias(legacy_id),
                };
                (
                    named,
                    field_map.location(index_id, Location::Var { key: index_id }),
                )
            })
            .collect();

        let values = ValueTable::read(container, project_dir, application_version);

        Ok(TaskCustomFields {
            fields,
            flags,
            outline_codes,
            values,
            budget,
            scale,
        })
    }

    /// The custom fields of one task that have a value. `data` and `data2`
    /// are its two fixed-data blocks, `meta` its FixedMeta record. Fails if
    /// the file's text limit is passed.
    pub fn read(
        &self,
        vars: &EntityVars<'_, '_>,
        data: &[u8],
        data2: &[u8],
        meta: &[u8],
    ) -> MppResult<Vec<CustomField>> {
        let mut out = Vec::new();
        let mut push = |name: &str, alias: &Option<String>, value: CustomFieldValue| {
            let text = match &value {
                CustomFieldValue::Text(s) | CustomFieldValue::OutlineCode(s) => s.len(),
                _ => 0,
            };
            self.budget.charge(text)?;
            self.budget.charge(alias.as_ref().map_or(0, String::len))?;
            out.push(CustomField {
                field: name.to_string(),
                alias: alias.clone(),
                value,
            });
            MppResult::Ok(())
        };

        for spec in &self.fields {
            if let Some(value) = self.value(spec, vars, data, data2) {
                push(&spec.name, &spec.alias, value)?;
            }
        }

        // `MppBitFlag.setValue`.
        for (named, (offset, mask)) in &self.flags {
            if get_int(meta, *offset) & mask != 0 {
                push(&named.name, &named.alias, CustomFieldValue::Flag(true))?;
            }
        }

        for (named, location) in &self.outline_codes {
            let Location::Var { key } = *location else {
                continue; // MPXJ reads outline codes from var data only
            };
            let Some(bytes) = vars.byte_array(key) else {
                continue;
            };
            if let Some(path) = self.values.outline_code(bytes, &self.budget)? {
                push(
                    &named.name,
                    &named.alias,
                    CustomFieldValue::OutlineCode(path),
                )?;
            }
        }

        Ok(out)
    }

    fn value(
        &self,
        spec: &FieldSpec,
        vars: &EntityVars<'_, '_>,
        data: &[u8],
        data2: &[u8],
    ) -> Option<CustomFieldValue> {
        let bytes = match spec.location {
            Location::Var { key } => vars.byte_array(key)?,
            Location::Fixed { block, offset } => {
                return fixed_value(spec, vars, data, data2, block, offset, &self.scale);
            }
        };

        // `VarDataFieldReader.getValue`: Text, Number and Date values can
        // refer to a lookup table value.
        if matches!(spec.kind, Kind::Text | Kind::Number | Kind::Date) {
            let marker = get_short(bytes, 0);
            if marker == VALUE_LIST_WITH_ID_MASK || marker == VALUE_LIST_WITHOUT_ID_MASK {
                return self.values.referenced(spec.kind, bytes);
            }
        }

        match spec.kind {
            Kind::Text => text(get_unicode_string(bytes, 0)),
            Kind::Date => {
                if bytes.len() == TEXT_VALUE_LENGTH {
                    text(get_unicode_string(bytes, 0))
                } else if bytes.len() >= 4 {
                    get_timestamp(bytes, 0).map(CustomFieldValue::Date)
                } else {
                    None
                }
            }
            Kind::Number => {
                (bytes.len() >= 8).then(|| CustomFieldValue::Number(get_double(bytes, 0)))
            }
            Kind::Duration => {
                if bytes.len() == TEXT_VALUE_LENGTH {
                    text(get_unicode_string(bytes, 0))
                } else if bytes.len() >= 4 {
                    let units = duration_units(spec.units, vars, data, data2);
                    duration(get_int(bytes, 0), units, &self.scale)
                } else {
                    None
                }
            }
            Kind::Cost if bytes.len() >= 8 => cost(get_double(bytes, 0)),
            Kind::Cost => None,
        }
    }
}

/// `FieldMap.FieldItem.readFixedData` for the custom field types: MPXJ
/// reads dates, durations and costs from fixed data, and nothing for text
/// or numbers.
fn fixed_value(
    spec: &FieldSpec,
    vars: &EntityVars<'_, '_>,
    data: &[u8],
    data2: &[u8],
    block: usize,
    offset: usize,
    scale: &DurationScale,
) -> Option<CustomFieldValue> {
    let bytes = block_of(data, data2, block)?;
    if offset >= bytes.len() {
        return None;
    }
    match spec.kind {
        Kind::Text | Kind::Number => None,
        Kind::Date => get_timestamp(bytes, offset).map(CustomFieldValue::Date),
        Kind::Duration => {
            let units = duration_units(spec.units, vars, data, data2);
            duration(get_int(bytes, offset), units, scale)
        }
        Kind::Cost => cost(get_double(bytes, offset)),
    }
}

/// The units of a Duration field, from its companion units field. A
/// missing value reads as 0, which is days (`MPPUtility.getDurationTimeUnits`).
fn duration_units(
    location: Option<Location>,
    vars: &EntityVars<'_, '_>,
    data: &[u8],
    data2: &[u8],
) -> TimeUnit {
    let raw = match location {
        Some(Location::Var { key }) => vars.byte_array(key).map_or(0, |b| get_short(b, 0)),
        Some(Location::Fixed { block, offset }) => {
            block_of(data, data2, block).map_or(0, |b| get_short(b, offset))
        }
        None => 0,
    };
    get_duration_time_units(raw, TimeUnit::Days)
}

fn block_of<'d>(data: &'d [u8], data2: &'d [u8], block: usize) -> Option<&'d [u8]> {
    match block {
        0 => Some(data),
        1 => Some(data2),
        _ => None,
    }
}

fn text(s: String) -> Option<CustomFieldValue> {
    (!s.is_empty()).then_some(CustomFieldValue::Text(s))
}

/// A raw duration of -1 means no value (`MPPUtility.getAdjustedDuration`).
fn duration(raw: i32, units: TimeUnit, scale: &DurationScale) -> Option<CustomFieldValue> {
    (raw != -1).then(|| CustomFieldValue::Duration(scale.duration(raw, units)))
}

/// Costs are stored in hundredths; below 0.1 of a hundredth reads as no
/// value, as task costs do (`FieldMap`'s `CURRENCY` case).
fn cost(raw: f64) -> Option<CustomFieldValue> {
    (raw.abs() >= 0.1).then(|| CustomFieldValue::Cost(raw / 100.0))
}

/// FixedMeta (offset, mask) of Flag1-20. Project 2010 has one layout;
/// 2013, 2016 and later share another (`MPP14Reader`'s
/// `PROJECT2010_TASK_META_DATA_BIT_FLAGS`,
/// `PROJECT2013_TASK_META_DATA_BIT_FLAGS` and
/// `PROJECT2016_TASK_META_DATA_BIT_FLAGS`).
fn flag_bits(application_version: u32) -> [(usize, i32); 20] {
    std::array::from_fn(|i| {
        if application_version <= 14 {
            (35, 0x40 << i)
        } else if i < 10 {
            (24, 0x02 << i)
        } else {
            (33, 0x02 << (i - 10))
        }
    })
}

/// Aliases of task fields, by legacy ID: the alias part of
/// `CustomFieldReader14.process`. Only the IDs of fields this module
/// reports are kept, one alias each (the last, as MPXJ's map keeps).
///
/// Entries can share one string, so each is counted in `budget`, and only
/// the ones kept are decoded.
fn parse_aliases(data: &[u8], budget: &TextBudget) -> MppResult<Vec<(i32, String)>> {
    let mut wanted: Vec<i32> = GROUPS.iter().flat_map(|g| g.2.iter().copied()).collect();
    wanted.extend(id::FLAG);
    wanted.extend(id::OUTLINE_CODE);
    wanted.sort_unstable();

    // Offset of each field's alias.
    let mut found: Vec<(i32, usize)> = Vec::new();
    let block_size = get_int(data, 0) as i64;
    let count = get_int(data, 8);
    let mut offset = 12usize;
    let mut index = 0;
    while index < count && (offset as i64) < block_size && offset + 8 <= data.len() {
        let field_id = get_int(data, offset);
        let alias_offset = get_int(data, offset + 4) as i64 + 4;
        offset += 8;
        index += 1;

        let legacy_id = field_id & 0xFFFF;
        if field_id & !0xFFFF != TASK_FIELD_BASE || wanted.binary_search(&legacy_id).is_err() {
            continue;
        }
        if alias_offset < 0 || alias_offset >= data.len() as i64 {
            continue;
        }
        let alias_offset = alias_offset as usize;
        // An empty string: its first character is the terminator.
        if get_short(data, alias_offset) == 0 {
            continue;
        }
        match found.binary_search_by_key(&legacy_id, |e| e.0) {
            Ok(i) => found[i].1 = alias_offset,
            Err(i) => found.insert(i, (legacy_id, alias_offset)),
        }
    }

    let mut aliases = Vec::with_capacity(found.len());
    for (legacy_id, alias_offset) in found {
        let alias = get_unicode_string(data, alias_offset);
        budget.charge(alias.len())?;
        aliases.push((legacy_id, alias));
    }
    Ok(aliases)
}

/// One value in the shared table (`CustomFieldValueItem`). Its data is
/// decoded from the table's var data when used.
struct Item {
    unique_id: i32,
    parent_unique_id: i32,
    value_type: i32,
}

impl Item {
    /// From a value's two fixed-data records; `fixed2` is empty if there is
    /// none. IDs are unsigned, as in MPXJ.
    fn read(fixed: &[u8], fixed2: &[u8], application_version: u32) -> Item {
        let (parent_offset, type_offset) = if application_version > 14 {
            (10, 16)
        } else {
            (8, 32)
        };
        Item {
            unique_id: get_unsigned_short(fixed, 4),
            parent_unique_id: get_unsigned_short(fixed, parent_offset),
            value_type: if fixed2.is_empty() {
                -1
            } else {
                get_unsigned_short(fixed2, type_offset)
            },
        }
    }
}

/// The project-wide table of lookup table and outline code values, the
/// `TBkndOutlCode` storage. Ported from `CustomFieldValueReader.process`
/// and `CustomFieldValueReader14`.
struct ValueTable<'a> {
    var_meta: VarMeta,
    var_data: Cow<'a, [u8]>,
    /// In the order they were read.
    items: Vec<Item>,
    /// `(unique_id, index into items)`, the last item per unique ID.
    by_id: Vec<(i32, usize)>,
    /// `(guid, index into items)`, the last item per GUID.
    by_guid: Vec<([u8; 16], usize)>,
}

impl<'a> ValueTable<'a> {
    fn empty() -> ValueTable<'a> {
        ValueTable {
            var_meta: VarMeta::empty(),
            var_data: Cow::Borrowed(&[]),
            items: Vec::new(),
            by_id: Vec::new(),
            by_guid: Vec::new(),
        }
    }

    /// An empty table if the storage is missing or a stream in it is
    /// unreadable: MPXJ requires it, but nothing else depends on it.
    fn read(
        container: &mut SliceContainer<'a>,
        project_dir: &str,
        application_version: u32,
    ) -> ValueTable<'a> {
        let dir = format!("{project_dir}/TBkndOutlCode");
        if !container.storage_exists(&dir) {
            return ValueTable::empty();
        }
        Self::try_read(container, &dir, application_version).unwrap_or_else(ValueTable::empty)
    }

    fn try_read(
        container: &mut SliceContainer<'a>,
        dir: &str,
        application_version: u32,
    ) -> Option<ValueTable<'a>> {
        let var_meta = VarMeta::parse(&container.stream(&format!("{dir}/VarMeta")).ok()?).ok()?;
        let var_data = container.stream(&format!("{dir}/Var2Data")).ok()?;
        let fixed_meta =
            FixedMeta::parse(&container.stream(&format!("{dir}/FixedMeta")).ok()?, 10).ok()?;
        let fixed_bytes = container.stream(&format!("{dir}/FixedData")).ok()?;
        let fixed_data = FixedData::parse_with_meta(&fixed_meta, &fixed_bytes, 0);
        // The second block gives each value's GUID and type. Without it
        // values still resolve by unique ID, as text.
        let fixed2_meta = container
            .stream(&format!("{dir}/Fixed2Meta"))
            .ok()
            .and_then(|b| FixedMeta::parse(&b, 10).ok());
        let fixed2_bytes = container.stream(&format!("{dir}/Fixed2Data")).ok();
        let fixed2_data = match (&fixed2_meta, &fixed2_bytes) {
            (Some(meta), Some(bytes)) => Some(FixedData::parse_with_meta(meta, bytes, 0)),
            _ => None,
        };

        let var2 = Var2Data::parse(&var_meta, &var_data);
        let mut items = Vec::new();
        let mut guids = Vec::new();
        for index in 0..fixed_data.item_count() {
            let Some(fixed) = fixed_data.byte_array(index) else {
                continue;
            };
            let fixed2 = fixed2_data
                .as_ref()
                .and_then(|d| d.byte_array(index))
                .unwrap_or(&[]);
            let item = Item::read(fixed, fixed2, application_version);
            if var2.byte_array(item.unique_id, VALUE_LIST_VALUE).is_none() {
                continue;
            }
            if let Some(guid) = get_guid(fixed2, 0) {
                guids.push((guid, items.len()));
            }
            items.push(item);
        }

        let mut by_id: Vec<(i32, usize)> = items
            .iter()
            .enumerate()
            .map(|(i, item)| (item.unique_id, i))
            .collect();
        crate::util::sort_dedup_keep_last(&mut by_id, |e| e.0);
        crate::util::sort_dedup_keep_last(&mut guids, |e| e.0);

        Some(ValueTable {
            var_meta,
            var_data,
            items,
            by_id,
            by_guid: guids,
        })
    }

    fn var2(&self) -> Var2Data<'_> {
        Var2Data::parse(&self.var_meta, &self.var_data)
    }

    fn by_id(&self, unique_id: i32) -> Option<&Item> {
        let i = self.by_id.binary_search_by_key(&unique_id, |e| e.0).ok()?;
        Some(&self.items[self.by_id[i].1])
    }

    fn by_guid(&self, guid: Option<[u8; 16]>) -> Option<&Item> {
        let guid = guid?;
        let i = self.by_guid.binary_search_by_key(&guid, |e| e.0).ok()?;
        Some(&self.items[self.by_guid[i].1])
    }

    fn data(&self, item: &Item) -> &[u8] {
        self.var2()
            .byte_array(item.unique_id, VALUE_LIST_VALUE)
            .unwrap_or(&[])
    }

    /// The item's value if it is text (`getTypedValue` gives text for the
    /// text type and for any type it does not decode).
    fn text(&self, item: &Item) -> Option<String> {
        use value_type::*;
        match item.value_type {
            DATE | DURATION | COST | NUMBER | FINISH_DATE => None,
            _ => Some(get_unicode_string(self.data(item), 0)),
        }
    }

    /// The item's value if it is a number (a cost is one too).
    fn number(&self, item: &Item) -> Option<f64> {
        match item.value_type {
            value_type::NUMBER => Some(get_double(self.data(item), 0)),
            value_type::COST => Some(get_double(self.data(item), 0) / 100.0),
            _ => None,
        }
    }

    fn date(&self, item: &Item) -> Option<MppDateTime> {
        match item.value_type {
            value_type::DATE | value_type::FINISH_DATE => get_timestamp(self.data(item), 0),
            _ => None,
        }
    }

    /// The value a lookup table reference in a task field refers to, if
    /// it has the field's type (`VarDataFieldReader.getValueByID` and
    /// `coerceValue`).
    fn referenced(&self, kind: Kind, bytes: &[u8]) -> Option<CustomFieldValue> {
        if bytes.len() == 4 {
            // A bare date, which MPXJ reads without being sure of it. It
            // only fits a date field.
            return match kind {
                Kind::Date => get_date(bytes, 2).map(|date| {
                    CustomFieldValue::Date(MppDateTime {
                        date,
                        seconds_since_midnight: 0,
                    })
                }),
                _ => None,
            };
        }
        let unique_id = get_int(bytes, 2);
        let guid = get_guid(bytes, 6);
        let item = if unique_id == -1 {
            self.by_guid(guid)
        } else {
            self.by_id(unique_id).or_else(|| self.by_guid(guid))
        }?;
        match kind {
            Kind::Text => self.text(item).and_then(text),
            Kind::Number => self.number(item).map(CustomFieldValue::Number),
            Kind::Date => self.date(item).map(CustomFieldValue::Date),
            Kind::Duration | Kind::Cost => None,
        }
    }

    /// An outline code value: a reference into this table, resolved to the
    /// path from the root, or else a bare unique ID whose own text is the
    /// value. Ported from `MPP14Reader.getCustomFieldOutlineCodeValue`.
    fn outline_code(&self, bytes: &[u8], budget: &TextBudget) -> MppResult<Option<String>> {
        let unique_id = get_int(bytes, 2);
        let value = if get_short(bytes, 0) & 0xFF00 != OUTLINE_CODE_LIST_MASK {
            self.var2().unicode_string(unique_id, VALUE_LIST_VALUE)
        } else {
            self.path(unique_id, budget)?
        };
        Ok(value.filter(|v| !v.is_empty()))
    }

    /// The text of `unique_id` prefixed by its ancestors' text, levels
    /// joined with ".". An ancestor that is missing or not text ends the
    /// path there; so does one that is its own parent, or the root (0).
    ///
    /// Fails, before joining them, if the levels are longer than what is
    /// left of `budget`; the caller counts the path itself.
    fn path(&self, unique_id: i32, budget: &TextBudget) -> MppResult<Option<String>> {
        let Some(leaf) = self.by_id(unique_id) else {
            return Ok(None);
        };
        let Some(text) = self.text(leaf) else {
            return Ok(None);
        };
        let mut len = text.len();
        budget.check(len)?;
        let mut levels = vec![text];
        let mut next = leaf.parent_unique_id;
        while next != 0 && levels.len() < MAX_CODE_LEVELS {
            let Some(item) = self.by_id(next) else {
                break;
            };
            let Some(level) = self.text(item) else {
                break;
            };
            len += level.len();
            budget.check(len)?;
            levels.push(level);
            if item.parent_unique_id == next {
                break;
            }
            next = item.parent_unique_id;
        }
        // Join from the root down. As in MPXJ, an empty prefix adds no
        // separator.
        let mut path = String::new();
        for level in levels.iter().rev() {
            if !path.is_empty() {
                path.push('.');
            }
            path.push_str(level);
        }
        Ok(Some(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16z(s: &str) -> Vec<u8> {
        s.encode_utf16()
            .chain(std::iter::once(0))
            .flat_map(|c| c.to_le_bytes())
            .collect()
    }

    /// An alias block: header, then `(field_id, alias)` entries.
    fn alias_block(entries: &[(i32, &str)]) -> Vec<u8> {
        let table_len = 12 + 8 * entries.len();
        let mut strings = Vec::new();
        let mut table = Vec::new();
        for (field_id, alias) in entries {
            table.extend_from_slice(&field_id.to_le_bytes());
            // Stored offset is 4 less than the real one.
            let at = (table_len + strings.len()) as i32 - 4;
            table.extend_from_slice(&at.to_le_bytes());
            strings.extend_from_slice(&utf16z(alias));
        }
        let size = (table_len + strings.len()) as i32;
        let mut data = Vec::new();
        data.extend_from_slice(&size.to_le_bytes());
        data.extend_from_slice(&size.to_le_bytes());
        data.extend_from_slice(&(entries.len() as i32).to_le_bytes());
        data.extend_from_slice(&table);
        data.extend_from_slice(&strings);
        data
    }

    fn no_limit() -> TextBudget {
        TextBudget::for_file(usize::MAX)
    }

    fn aliases_of(data: &[u8]) -> Vec<(i32, String)> {
        parse_aliases(data, &no_limit()).expect("no limit")
    }

    #[test]
    fn aliases_keep_task_fields_this_module_reports() {
        let data = alias_block(&[
            (TASK_FIELD_BASE | 51, "Trade"),
            (0x0C40_0000 | 51, "Resource text"), // a resource field
            (TASK_FIELD_BASE | 14, "Task name"), // not a custom field
            (TASK_FIELD_BASE | 416, "Phase"),
            (TASK_FIELD_BASE | 51, "Trade 2"), // the later alias wins
        ]);
        assert_eq!(
            aliases_of(&data),
            vec![(51, "Trade 2".to_string()), (416, "Phase".to_string())]
        );
    }

    #[test]
    fn aliases_survive_hostile_counts_and_offsets() {
        let mut data = alias_block(&[(TASK_FIELD_BASE | 51, "Trade")]);
        // A huge count and block size stop at the end of the data.
        data[0..4].copy_from_slice(&i32::MAX.to_le_bytes());
        data[8..12].copy_from_slice(&i32::MAX.to_le_bytes());
        assert_eq!(aliases_of(&data), vec![(51, "Trade".to_string())]);
        // Offsets out of range are skipped.
        data[16..20].copy_from_slice(&(-100i32).to_le_bytes());
        assert!(aliases_of(&data).is_empty());
        data[16..20].copy_from_slice(&i32::MAX.to_le_bytes());
        assert!(aliases_of(&data).is_empty());
        for len in 0..data.len() {
            let _ = aliases_of(&data[..len]);
        }
    }

    #[test]
    fn flag_bits_follow_mpxj_tables() {
        let p2010 = flag_bits(14);
        assert_eq!(p2010[0], (35, 0x40));
        assert_eq!(p2010[19], (35, 0x2000000));
        let p2013 = flag_bits(15);
        assert_eq!(p2013[0], (24, 0x0002));
        assert_eq!(p2013[9], (24, 0x0400));
        assert_eq!(p2013[10], (33, 0x002));
        assert_eq!(p2013[19], (33, 0x400));
        assert_eq!(flag_bits(16), p2013);
    }

    #[test]
    fn wanted_covers_every_located_field() {
        let ids = wanted();
        assert_eq!(ids.len(), 30 + 10 + 10 + 20 + 10 + 10 + 10 + 10 + 10);
        assert!(ids.contains(&417) && ids.contains(&435) && ids.contains(&343));
    }

    /// A table of three text values: 1 "A" (root), 2 "B" (child of 1), 3
    /// "C" (its own parent), and 4, whose parent 5 does not exist.
    fn table() -> ValueTable<'static> {
        let mut var_meta = Vec::new();
        var_meta.extend_from_slice(&(0xFADFADBAu32 as i32).to_le_bytes());
        var_meta.extend_from_slice(&0i32.to_le_bytes());
        var_meta.extend_from_slice(&4i32.to_le_bytes());
        var_meta.extend_from_slice(&[0u8; 12]);
        let mut var_data = Vec::new();
        for (uid, text) in [(1i32, "A"), (2, "B"), (3, "C"), (4, "D")] {
            var_meta.extend_from_slice(&uid.to_le_bytes());
            var_meta.extend_from_slice(&(var_data.len() as i32).to_le_bytes());
            var_meta.extend_from_slice(&(VALUE_LIST_VALUE as i16).to_le_bytes());
            var_meta.extend_from_slice(&[0u8; 2]);
            let s = utf16z(text);
            var_data.extend_from_slice(&(s.len() as i32).to_le_bytes());
            var_data.extend_from_slice(&s);
        }
        let item = |unique_id, parent_unique_id| Item {
            unique_id,
            parent_unique_id,
            value_type: 21,
        };
        let items = vec![item(1, 0), item(2, 1), item(3, 3), item(4, 5)];
        let by_id = items
            .iter()
            .enumerate()
            .map(|(i, it)| (it.unique_id, i))
            .collect();
        ValueTable {
            var_meta: VarMeta::parse(&var_meta).unwrap(),
            var_data: Cow::Owned(var_data),
            items,
            by_id,
            by_guid: Vec::new(),
        }
    }

    fn reference(marker: i32, unique_id: i32) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(&(marker as i16).to_le_bytes());
        b.extend_from_slice(&unique_id.to_le_bytes());
        b.extend_from_slice(&[0u8; 20]);
        b
    }

    #[test]
    fn outline_code_paths_follow_parents() {
        let t = table();
        let code = |uid| {
            t.outline_code(&reference(0x0701, uid), &no_limit())
                .unwrap()
        };
        assert_eq!(code(1).as_deref(), Some("A"));
        assert_eq!(code(2).as_deref(), Some("A.B"));
        // Its own parent: MPXJ repeats it once, then stops.
        assert_eq!(code(3).as_deref(), Some("C.C"));
        assert_eq!(code(4).as_deref(), Some("D"));
        assert_eq!(code(99), None);
        // Not a reference: the unique ID's own text, without its parents.
        assert_eq!(
            t.outline_code(&reference(0x0001, 2), &no_limit())
                .unwrap()
                .as_deref(),
            Some("B")
        );
    }

    #[test]
    fn outline_code_cycles_end() {
        let mut t = table();
        t.items[0].parent_unique_id = 2; // 1 -> 2 -> 1 -> ...
        let path = t
            .outline_code(&reference(0x0701, 2), &no_limit())
            .unwrap()
            .unwrap();
        assert_eq!(path.split('.').count(), MAX_CODE_LEVELS);
    }

    #[test]
    fn item_ids_are_unsigned() {
        for (version, parent_at, type_at) in [(14, 8, 32), (15, 10, 16), (16, 10, 16)] {
            let mut fixed = [0u8; 40];
            let mut fixed2 = [0u8; 40];
            fixed[4..6].copy_from_slice(&40000u16.to_le_bytes());
            fixed[parent_at..parent_at + 2].copy_from_slice(&65535u16.to_le_bytes());
            fixed2[type_at..type_at + 2].copy_from_slice(&21u16.to_le_bytes());
            let item = Item::read(&fixed, &fixed2, version);
            assert_eq!(
                (item.unique_id, item.parent_unique_id, item.value_type),
                (40000, 65535, 21)
            );
            assert_eq!(Item::read(&fixed, &[], version).value_type, -1);
        }
    }

    #[test]
    fn text_is_limited_in_proportion_to_the_file() {
        let budget = TextBudget::for_file(1000);
        assert_eq!(budget.limit, 16 * 1000 + 1024 * 1024);
        budget.charge(budget.limit - 1).unwrap();
        budget.charge(1).unwrap();
        budget.charge(0).unwrap();
        assert_eq!(budget.charge(1).unwrap_err().kind(), "output_too_large");
        assert!(budget.charge(usize::MAX).is_err());
        assert_eq!(TextBudget::for_file(usize::MAX).limit, usize::MAX);
    }

    #[test]
    fn aliases_and_paths_stop_at_the_limit() {
        let limit = |limit| TextBudget {
            used: Cell::new(0),
            limit,
        };
        let data = alias_block(&[
            (TASK_FIELD_BASE | 51, "Trade"),
            (TASK_FIELD_BASE | 51, "Zone"), // replaces "Trade", which is not counted
            (TASK_FIELD_BASE | 54, "Phase"),
        ]);
        assert_eq!(parse_aliases(&data, &limit(9)).unwrap().len(), 2);
        assert!(parse_aliases(&data, &limit(8)).is_err());

        let mut t = table();
        t.items[0].parent_unique_id = 2; // 64 levels of one letter
        let code = |max| t.outline_code(&reference(0x0701, 2), &limit(max));
        assert!(code(MAX_CODE_LEVELS).unwrap().is_some());
        assert!(code(MAX_CODE_LEVELS - 1).is_err());
    }

    #[test]
    fn references_resolve_only_to_values_of_the_field_type() {
        let t = table();
        assert_eq!(
            t.referenced(Kind::Text, &reference(0x0701, 2)),
            Some(CustomFieldValue::Text("B".to_string()))
        );
        assert_eq!(t.referenced(Kind::Number, &reference(0x0701, 2)), None);
        assert_eq!(t.referenced(Kind::Date, &reference(0x0701, 2)), None);
        assert_eq!(t.referenced(Kind::Text, &reference(0x0701, 42)), None);
        let bare_date = [0x01, 0x07, 0x10, 0x27];
        assert!(matches!(
            t.referenced(Kind::Date, &bare_date),
            Some(CustomFieldValue::Date(_))
        ));
        assert_eq!(t.referenced(Kind::Text, &bare_date), None);
    }

    #[test]
    fn value_helpers_drop_empty_values() {
        assert_eq!(text(String::new()), None);
        assert_eq!(
            duration(-1, TimeUnit::Days, &DurationScale::new(0, 0, 0)),
            None
        );
        assert_eq!(cost(0.05), None);
        assert_eq!(cost(250.0), Some(CustomFieldValue::Cost(2.5)));
    }
}
