//! Writes the C interface's JSON.
//!
//! The output is byte for byte what `serde_json::to_string` gives. The
//! difference is in what it takes: the model's field names are written as
//! they are, where `serde_json` looks for characters to escape in every one
//! of them, and whole numbers and plain text have a direct path. Everything
//! else is handed to `serde_json`.

use serde::ser::{
    Impossible, Serialize, SerializeSeq, SerializeStruct, SerializeStructVariant, SerializeTuple,
    SerializeTupleStruct, SerializeTupleVariant, Serializer,
};
use serde_json::{Error, Result};

/// Append `value` to `out` as JSON. Maps are not supported, as the model has
/// none.
pub(crate) fn write(value: &impl Serialize, out: &mut Vec<u8>) -> Result<()> {
    value.serialize(Writer { out })
}

struct Writer<'a> {
    out: &'a mut Vec<u8>,
}

impl<'a> Writer<'a> {
    fn push(self, json: &[u8]) -> Result<()> {
        self.out.extend_from_slice(json);
        Ok(())
    }

    /// Write `value` as `serde_json` does.
    fn delegate(self, value: &(impl Serialize + ?Sized)) -> Result<()> {
        serde_json::to_writer(self.out, value)
    }

    fn integer(self, negative: bool, mut value: u64) -> Result<()> {
        let mut digits = [0u8; 20];
        let mut start = digits.len();
        loop {
            start -= 1;
            digits[start] = b'0' + (value % 10) as u8;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        if negative {
            self.out.push(b'-');
        }
        self.push(&digits[start..])
    }

    /// Start a list or an object, which ends with `end`.
    fn open(self, start: u8, end: &'static [u8]) -> Items<'a> {
        self.out.push(start);
        Items {
            out: self.out,
            first: true,
            end,
        }
    }

    /// Start `{"variant":`, which ends with one more `}`.
    fn open_variant(self, variant: &str) {
        self.out.extend_from_slice(b"{\"");
        self.out.extend_from_slice(variant.as_bytes());
        self.out.extend_from_slice(b"\":");
    }
}

/// The inside of a list or an object.
struct Items<'a> {
    out: &'a mut Vec<u8>,
    first: bool,
    end: &'static [u8],
}

impl Items<'_> {
    fn comma(&mut self) {
        if !std::mem::take(&mut self.first) {
            self.out.push(b',');
        }
    }

    fn item(&mut self, value: &(impl Serialize + ?Sized)) -> Result<()> {
        self.comma();
        value.serialize(Writer { out: self.out })
    }

    /// A field. Its name is a Rust one, with nothing in it to escape.
    fn field(&mut self, name: &str, value: &(impl Serialize + ?Sized)) -> Result<()> {
        self.comma();
        self.out.push(b'"');
        self.out.extend_from_slice(name.as_bytes());
        self.out.extend_from_slice(b"\":");
        value.serialize(Writer { out: self.out })
    }

    fn close(self) -> Result<()> {
        self.out.extend_from_slice(self.end);
        Ok(())
    }
}

impl<'a> Serializer for Writer<'a> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = Items<'a>;
    type SerializeTuple = Items<'a>;
    type SerializeTupleStruct = Items<'a>;
    type SerializeTupleVariant = Items<'a>;
    type SerializeMap = Impossible<(), Error>;
    type SerializeStruct = Items<'a>;
    type SerializeStructVariant = Items<'a>;

    fn serialize_bool(self, value: bool) -> Result<()> {
        self.push(if value { b"true" } else { b"false" })
    }

    fn serialize_i8(self, value: i8) -> Result<()> {
        self.serialize_i64(value.into())
    }

    fn serialize_i16(self, value: i16) -> Result<()> {
        self.serialize_i64(value.into())
    }

    fn serialize_i32(self, value: i32) -> Result<()> {
        self.serialize_i64(value.into())
    }

    fn serialize_i64(self, value: i64) -> Result<()> {
        self.integer(value < 0, value.unsigned_abs())
    }

    fn serialize_u8(self, value: u8) -> Result<()> {
        self.integer(false, value.into())
    }

    fn serialize_u16(self, value: u16) -> Result<()> {
        self.integer(false, value.into())
    }

    fn serialize_u32(self, value: u32) -> Result<()> {
        self.integer(false, value.into())
    }

    fn serialize_u64(self, value: u64) -> Result<()> {
        self.integer(false, value)
    }

    fn serialize_f32(self, value: f32) -> Result<()> {
        self.delegate(&value)
    }

    fn serialize_f64(self, value: f64) -> Result<()> {
        // Larger whole numbers get an exponent.
        const LIMIT: f64 = 1e15;
        let whole = value as i64;
        if value.abs() < LIMIT && whole as f64 == value {
            self.out.reserve(20);
            Writer { out: self.out }.integer(value.is_sign_negative(), whole.unsigned_abs())?;
            self.push(b".0")
        } else {
            self.delegate(&value)
        }
    }

    fn serialize_char(self, value: char) -> Result<()> {
        self.delegate(&value)
    }

    fn serialize_str(self, value: &str) -> Result<()> {
        // No early exit, which lets the compiler check many bytes at once.
        let escape = |found, &b: &u8| found | (b < b' ') | (b == b'"') | (b == b'\\');
        if value.as_bytes().iter().fold(false, escape) {
            return self.delegate(value);
        }
        self.out.reserve(value.len() + 2);
        self.out.push(b'"');
        self.out.extend_from_slice(value.as_bytes());
        self.push(b"\"")
    }

    fn serialize_bytes(self, value: &[u8]) -> Result<()> {
        value.serialize(self)
    }

    fn serialize_none(self) -> Result<()> {
        self.serialize_unit()
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<()> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<()> {
        self.push(b"null")
    }

    fn serialize_unit_struct(self, _: &'static str) -> Result<()> {
        self.serialize_unit()
    }

    fn serialize_unit_variant(self, _: &'static str, _: u32, variant: &'static str) -> Result<()> {
        self.serialize_str(variant)
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        value: &T,
    ) -> Result<()> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<()> {
        let Writer { out } = self;
        Writer { out }.open_variant(variant);
        value.serialize(Writer { out })?;
        Writer { out }.push(b"}")
    }

    fn serialize_seq(self, _: Option<usize>) -> Result<Items<'a>> {
        Ok(self.open(b'[', b"]"))
    }

    fn serialize_tuple(self, _: usize) -> Result<Items<'a>> {
        Ok(self.open(b'[', b"]"))
    }

    fn serialize_tuple_struct(self, _: &'static str, _: usize) -> Result<Items<'a>> {
        Ok(self.open(b'[', b"]"))
    }

    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> Result<Items<'a>> {
        let Writer { out } = self;
        Writer { out }.open_variant(variant);
        Ok(Writer { out }.open(b'[', b"]}"))
    }

    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap> {
        Err(serde::ser::Error::custom("the model has no maps"))
    }

    fn serialize_struct(self, _: &'static str, _: usize) -> Result<Items<'a>> {
        Ok(self.open(b'{', b"}"))
    }

    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> Result<Items<'a>> {
        let Writer { out } = self;
        Writer { out }.open_variant(variant);
        Ok(Writer { out }.open(b'{', b"}}"))
    }
}

/// The traits for what has unnamed items, and the method each calls one by.
macro_rules! unnamed_items {
    ($($name:ident $method:ident),*) => {
        $(impl $name for Items<'_> {
            type Ok = ();
            type Error = Error;

            fn $method<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
                self.item(value)
            }

            fn end(self) -> Result<()> {
                self.close()
            }
        })*
    };
}

unnamed_items!(
    SerializeSeq serialize_element,
    SerializeTuple serialize_element,
    SerializeTupleStruct serialize_field,
    SerializeTupleVariant serialize_field
);

macro_rules! named_fields {
    ($($name:ident),*) => {
        $(impl $name for Items<'_> {
            type Ok = ();
            type Error = Error;

            fn serialize_field<T: Serialize + ?Sized>(
                &mut self,
                name: &'static str,
                value: &T,
            ) -> Result<()> {
                self.field(name, value)
            }

            fn end(self) -> Result<()> {
                self.close()
            }
        })*
    };
}

named_fields!(SerializeStruct, SerializeStructVariant);

#[cfg(test)]
mod tests {
    use serde::Serialize;

    use super::write;
    use crate::model::{CustomField, CustomFieldValue, TaskMode};
    use crate::util::{MppDate, MppDateTime, MppDuration, TimeUnit};

    fn assert_same(value: &impl Serialize) {
        let mut json = Vec::new();
        write(value, &mut json).unwrap();
        let json = String::from_utf8(json).unwrap();
        assert_eq!(json, serde_json::to_string(value).unwrap());
    }

    #[test]
    fn values_are_written_as_serde_json_writes_them() {
        #[derive(Serialize)]
        enum Shapes {
            Unit,
            One(i32),
            Two(i32, String),
            Named { a: Option<u8>, b: () },
        }
        #[derive(Serialize)]
        struct Empty {}

        for number in [
            0.0,
            -0.0,
            1.0,
            -40.0,
            0.1,
            -12.345,
            999_999_999_999_999.0,
            1e15,
            1e16,
            1e17,
            1e21,
            -1e300,
            5e-324,
            f64::MAX,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            9_007_199_254_740_993.0,
            1.0 / 3.0,
        ] {
            assert_same(&number);
        }
        assert_same(&[i64::MIN, -1, 0, 10, 99, i64::MAX]);
        assert_same(&(u64::MAX, u8::MAX, i8::MIN, 1.5f32, 'x', true, false));
        for text in [
            "",
            "plain",
            "say \"hi\"",
            "a\\b",
            "tab\t",
            "\u{1}",
            "\u{7f}",
            "é€😀",
        ] {
            assert_same(&text);
        }
        let named = Shapes::Named { a: None, b: () };
        let two = Shapes::Two(2, "x".into());
        assert_same(&[Shapes::Unit, Shapes::One(1), two, named]);
        assert_same(&(Empty {}, Vec::<i32>::new(), [Some(1), None]));
        assert_same(&[TaskMode::AutoScheduled]);
    }

    #[test]
    fn dates_and_custom_fields_are_written_as_serde_json_writes_them() {
        for (year, seconds) in [
            (2024, 8 * 3600 + 61),
            (-5, 0),
            (12_345, 1),
            (7, 400_000_000),
        ] {
            let date = MppDate::new(year, 3, 9);
            let value = CustomFieldValue::Date(MppDateTime {
                date,
                seconds_since_midnight: seconds,
            });
            assert_same(&date);
            assert_same(&CustomField {
                field: "Date1".into(),
                alias: None,
                value,
            });
        }
        assert_same(&CustomFieldValue::Duration(MppDuration {
            value: 1.25,
            units: TimeUnit::Days,
        }));
    }
}
