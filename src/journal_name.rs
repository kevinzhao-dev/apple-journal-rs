//! Read journal names from Coherence's CRDT string table.
//!
//! The blob has an eight-byte header (`crdt` and a little-endian version),
//! followed by protobuf. Field 6 contains the string table; its repeated field 2
//! holds length-delimited UTF-8 strings. Journal stores the title value just
//! before the `title` key in that table. This reads that layout, not CRDT history.

pub(crate) fn decode(blob: &[u8]) -> Option<&str> {
    if !blob.starts_with(b"crdt") {
        return None;
    }
    let mut data = blob.get(8..)?;
    let mut table = None;
    while !data.is_empty() {
        let (number, value) = field(&mut data)?;
        if number == 6 {
            // Do not choose between multiple or incorrectly typed tables.
            if table.is_some() {
                return None;
            }
            table = Some(value?);
        }
    }
    let mut data = table?;
    let mut previous = None;
    let mut name = None;
    while !data.is_empty() {
        let (number, value) = field(&mut data)?;
        if number == 2 {
            let text = std::str::from_utf8(value?).ok()?;
            if text == "title" {
                if name.is_some() {
                    return None;
                }
                name = Some(previous?);
            }
            previous = Some(text);
        }
    }
    name.filter(|s| !s.is_empty())
}

/// Consume one protobuf field, preserving byte boundaries even when tags or
/// lengths happen to be printable ASCII. Non-byte scalar fields are skipped.
fn field<'a>(data: &mut &'a [u8]) -> Option<(u64, Option<&'a [u8]>)> {
    let tag = varint(data)?;
    let number = tag >> 3;
    if number == 0 || number > 0x1fff_ffff {
        return None;
    }
    let value = match tag & 7 {
        0 => {
            varint(data)?;
            None
        }
        1 => {
            take(data, 8)?;
            None
        }
        2 => {
            let len = usize::try_from(varint(data)?).ok()?;
            Some(take(data, len)?)
        }
        5 => {
            take(data, 4)?;
            None
        }
        _ => return None,
    };
    Some((number, value))
}

fn take<'a>(data: &mut &'a [u8], len: usize) -> Option<&'a [u8]> {
    let (value, rest) = data.split_at_checked(len)?;
    *data = rest;
    Some(value)
}

fn varint(data: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..70).step_by(7) {
        let (&byte, rest) = data.split_first()?;
        *data = rest;
        if shift == 63 && byte > 1 {
            return None;
        }
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_utf8_table_and_skips_unrelated_binary_fields() {
        let mut blob = b"crdt\x05\0\0\0".to_vec();
        // Unknown varint, fixed64, bytes containing a misleading title, fixed32.
        blob.extend_from_slice(b"\x08\x80\x01\x19titleXYZ\x22\x05title\x2dABCD");
        blob.extend_from_slice(b"\x32\x0c\x12\x03\xe6\x97\x85\x12\x05title");
        assert_eq!(decode(&blob), Some("旅"));
        // Every truncation through the table must fail without guessing.
        for len in 0..blob.len() {
            assert_eq!(decode(&blob[..len]), None, "prefix length {len}");
        }
    }

    #[test]
    fn rejects_missing_invalid_and_ambiguous_names() {
        for payload in [
            b"".as_slice(),
            b"\x32\x07\x12\x05title",                       // no title value
            b"\x32\x09\x12\0\x12\x05title",                 // empty title value
            b"\x32\x0a\x12\x01\xff\x12\x05title",           // invalid UTF-8
            b"\x32\x0a\x12\x01A\x12\x05title\x32\0",        // duplicate table
            b"\x32\x11\x12\x01A\x12\x05title\x12\x05title", // ambiguous key
            b"\x30\x01",                                    // table has scalar type
            b"\x32\x02\x10\x01",                            // string has scalar type
            b"\x00",                                        // invalid field number
            b"\x0b",                                        // unsupported group
            b"\x32\xff\xff\xff\xff\xff\xff\xff\xff\xff\x02", // overflow
            b"\x32\x80",                                    // unterminated varint
            b"\x09short",                                   // truncated fixed64
            b"\x0dabc",                                     // truncated fixed32
        ] {
            let mut blob = b"crdt\x05\0\0\0".to_vec();
            blob.extend_from_slice(payload);
            assert_eq!(decode(&blob), None, "{payload:?}");
        }
        assert_eq!(decode(b"unknown!\x32\x0a\x12\x01A\x12\x05title"), None);
    }
}
