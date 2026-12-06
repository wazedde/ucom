//! Reading Unity's binary serialized files, such as those in `Library/`, that include their type
//! tree.
//!
//! The type tree describes each field (name, size, whether it is an array and whether it is
//! aligned), so the values can be read without knowing Unity's layout in advance. Only what ucom
//! needs is kept: the top-level fields of each object, with integers and nested fields, and the
//! GUIDs of the files the objects refer to. Every object must be read to exactly its stored size,
//! which catches a format ucom misreads.
//!
//! Supported: format 17 and later (Unity 5.5 and later; 17 in Unity 2017.4, 22 in Unity 2021.3, 23
//! in Unity 6.6). Older formats, and files without a type tree, give an [`Unsupported`] error.

use anyhow::{Context, anyhow, ensure};

/// The oldest format read here (Unity 5.5).
const MIN_FORMAT: u32 = 17;
/// The first format whose type tree nodes end with a reference type hash.
const REF_TYPE_HASH_FORMAT: u32 = 19;
/// The first format that lists the types each type depends on.
const TYPE_DEPENDENCIES_FORMAT: u32 = 21;
/// The first format with 64-bit sizes and offsets in its header and object table.
const LARGE_FILES_FORMAT: u32 = 22;
/// The first format with its type trees in a blob of their own (`mhtt`).
const TYPE_TREE_BLOB_FORMAT: u32 = 23;

/// A file ucom cannot read by design: a format before [`MIN_FORMAT`], or one without a type tree.
#[derive(Debug)]
pub struct Unsupported(String);

impl std::fmt::Display for Unsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unsupported {}

/// The class id of `MonoBehaviour`, whose types also store a script id.
const MONO_BEHAVIOUR_CLASS: i32 = 114;
/// A node flag: the node is an array (a size, then that many items).
const ARRAY_FLAG: u8 = 1;
/// A meta flag: the field is followed by padding to a multiple of 4 bytes.
const ALIGN_FLAG: u32 = 0x4000;
/// A name or type offset with this bit points into Unity's common strings, not the file's.
const COMMON_STRING_FLAG: u32 = 0x8000_0000;

/// What ucom reads from a serialized file.
#[derive(Debug)]
pub struct SerializedFile {
    pub objects: Vec<Object>,
    /// The GUIDs of the files that objects refer to: a reference with file id `n` (from 1) points
    /// into the file at `externals[n - 1]`.
    pub externals: Vec<String>,
}

/// An object in a serialized file: its class and top-level fields.
#[derive(Debug)]
pub struct Object {
    pub class_id: i32,
    pub fields: Vec<(String, Value)>,
}

impl Object {
    /// The top-level field `name`, if there is one.
    pub fn field(&self, name: &str) -> Option<&Value> {
        self.fields
            .iter()
            .find_map(|(field, value)| (field == name).then_some(value))
    }
}

/// A field's value, as far as ucom reads it.
#[derive(Debug, PartialEq)]
pub enum Value {
    /// An integer (or bool) of 1, 2, 4 or 8 bytes.
    Int(i64),
    /// A field with fields of its own, in order. Unity's common names (`m_FileID`, `data`) are not
    /// read, so the fields are found by position.
    Struct(Vec<Value>),
    /// Anything else: arrays, strings, and values of other sizes.
    Other,
}

impl SerializedFile {
    pub fn parse(data: &[u8]) -> anyhow::Result<Self> {
        // The header is big-endian.
        let mut header = Reader::new(data, false);
        header.pos = 8;
        let format = header.u32()?;
        if format < MIN_FORMAT {
            return Err(
                Unsupported(format!("serialized file format {format} is not supported")).into(),
            );
        }
        let (metadata_start, data_offset) = if format >= LARGE_FILES_FORMAT {
            header.pos = 32;
            (48, usize::try_from(header.u64()?)?)
        } else {
            header.pos = 12;
            (20, header.u32()? as usize)
        };
        header.pos = 16;
        let little_endian = header.u8()? == 0;

        let mut r = Reader::new(data, little_endian);
        r.pos = metadata_start;
        r.c_string()?; // Unity version
        r.i32()?; // target platform
        if r.u8()? == 0 {
            return Err(Unsupported("the file has no type tree".to_string()).into());
        }
        let type_count = r.count()?;
        let mut types = Vec::with_capacity(type_count);
        for _ in 0..type_count {
            types.push(read_type(&mut r, format)?);
        }

        let object_count = r.count()?;
        let mut entries = Vec::with_capacity(object_count);
        for _ in 0..object_count {
            r.align4();
            r.i64()?; // path id
            let start = if format >= LARGE_FILES_FORMAT {
                usize::try_from(r.i64()?)?
            } else {
                r.u32()? as usize
            };
            let size = r.u32()? as usize;
            let type_index = r.count()?;
            entries.push((start, size, type_index));
        }

        let script_count = r.count()?;
        for _ in 0..script_count {
            r.i32()?;
            r.align4();
            r.i64()?;
        }

        let external_count = r.count()?;
        let mut externals = Vec::with_capacity(external_count);
        for _ in 0..external_count {
            r.c_string()?;
            externals.push(guid_text(r.bytes(16)?));
            r.i32()?; // type
            r.c_string()?; // path
        }

        let objects = entries
            .into_iter()
            .map(|(start, size, type_index)| {
                let ty = types
                    .get(type_index)
                    .ok_or_else(|| anyhow!("object with unknown type {type_index}"))?;
                let start = data_offset
                    .checked_add(start)
                    .ok_or_else(|| anyhow!("object outside the file"))?;
                read_object(data, little_endian, start, size, ty)
            })
            .collect::<anyhow::Result<_>>()?;

        Ok(Self { objects, externals })
    }

    /// The GUID of the file a reference (`PPtr`) points into, or `None` for a null reference. A
    /// reference holds a file id (0 for none, otherwise an index into the externals from 1) and the
    /// object's id in that file.
    pub fn referenced_guid(&self, reference: &Value) -> anyhow::Result<Option<&str>> {
        match reference {
            Value::Struct(fields) => match fields.as_slice() {
                [Value::Int(0), ..] => Ok(None),
                &[Value::Int(file_id), ..] => usize::try_from(file_id - 1)
                    .ok()
                    .and_then(|i| self.externals.get(i))
                    .map(|guid| Some(guid.as_str()))
                    .ok_or_else(|| anyhow!("reference to unknown file {file_id}")),
                _ => Err(anyhow!("not a reference")),
            },
            _ => Err(anyhow!("not a reference")),
        }
    }

    /// The first object of class `class_id`, if there is one.
    pub fn object(&self, class_id: i32) -> Option<&Object> {
        self.objects.iter().find(|o| o.class_id == class_id)
    }
}

/// A type: its class and its type tree.
struct Type {
    class_id: i32,
    nodes: Vec<Node>,
    /// The children of each node, by index.
    children: Vec<Vec<usize>>,
}

/// A type tree node: one field.
struct Node {
    level: u8,
    flags: u8,
    /// The field name, or `None` for one of Unity's common strings.
    name: Option<String>,
    size: i32,
    meta_flags: u32,
}

fn read_type(r: &mut Reader, format: u32) -> anyhow::Result<Type> {
    let class_id = r.i32()?;
    r.u8()?; // stripped
    let script_index = r.i16()?;
    if class_id == MONO_BEHAVIOUR_CLASS || script_index >= 0 {
        r.bytes(16)?; // script id
    }
    r.bytes(16)?; // old type hash
    if format >= TYPE_TREE_BLOB_FORMAT {
        r.bytes(16)?;
        r.u32()?; // blob size
        ensure!(r.bytes(4)? == b"mhtt", "unexpected type tree blob");
        r.u32()?; // blob version
    }

    let node_count = r.count()?;
    let strings_size = r.count()?;
    let mut raw = Vec::with_capacity(node_count);
    for _ in 0..node_count {
        r.u16()?; // version
        let level = r.u8()?;
        let flags = r.u8()?;
        r.u32()?; // type name
        let name = r.u32()?;
        let size = r.i32()?;
        r.i32()?; // index
        let meta_flags = r.u32()?;
        if format >= REF_TYPE_HASH_FORMAT {
            r.u64()?; // ref type hash
        }
        raw.push((level, flags, name, size, meta_flags));
    }
    let strings = r.bytes(strings_size)?;
    if format >= TYPE_DEPENDENCIES_FORMAT {
        let dependencies = r.count()?;
        r.bytes(
            dependencies
                .checked_mul(4)
                .ok_or_else(|| anyhow!("bad type"))?,
        )?;
    }

    let nodes: Vec<Node> = raw
        .into_iter()
        .map(|(level, flags, name, size, meta_flags)| Node {
            level,
            flags,
            name: local_string(strings, name),
            size,
            meta_flags,
        })
        .collect();
    let children = children_of(&nodes)?;
    Ok(Type {
        class_id,
        nodes,
        children,
    })
}

/// The string at `offset` in the file's string buffer, or `None` for a common string.
fn local_string(strings: &[u8], offset: u32) -> Option<String> {
    if offset & COMMON_STRING_FLAG != 0 {
        return None;
    }
    let rest = strings.get(offset as usize..)?;
    let end = rest.iter().position(|&b| b == 0)?;
    Some(String::from_utf8_lossy(&rest[..end]).into_owned())
}

/// The children of each node. Nodes are stored depth first, each with its level.
fn children_of(nodes: &[Node]) -> anyhow::Result<Vec<Vec<usize>>> {
    let mut children = vec![Vec::new(); nodes.len()];
    let mut parents: Vec<usize> = Vec::new();
    for (i, node) in nodes.iter().enumerate() {
        parents.truncate(node.level as usize);
        if let Some(&parent) = parents.last() {
            children[parent].push(i);
        } else {
            ensure!(i == 0, "type tree with more than one root");
        }
        ensure!(
            parents.len() == node.level as usize,
            "type tree skips a level"
        );
        parents.push(i);
    }
    Ok(children)
}

fn read_object(
    data: &[u8],
    little_endian: bool,
    start: usize,
    size: usize,
    ty: &Type,
) -> anyhow::Result<Object> {
    let end = start
        .checked_add(size)
        .filter(|&end| end <= data.len())
        .ok_or_else(|| anyhow!("object outside the file"))?;
    let mut r = Reader::new(&data[start..end], little_endian);
    let root = ty.children.first().context("empty type tree")?;
    let fields = root
        .iter()
        .map(|&i| {
            let value = read_value(&mut r, ty, i, 0)?;
            Ok((ty.nodes[i].name.clone().unwrap_or_default(), value))
        })
        .collect::<anyhow::Result<_>>()?;
    ensure!(
        r.pos == size,
        "object of class {} read as {} bytes, stored as {size}",
        ty.class_id,
        r.pos
    );
    Ok(Object {
        class_id: ty.class_id,
        fields,
    })
}

fn read_value(r: &mut Reader, ty: &Type, index: usize, depth: usize) -> anyhow::Result<Value> {
    ensure!(depth < 64, "type tree too deep");
    let node = &ty.nodes[index];
    let children = &ty.children[index];
    let value = if node.flags & ARRAY_FLAG != 0 {
        let item = *children.get(1).context("array without items")?;
        let count = r.count()?;
        ensure!(count <= r.remaining(), "array larger than the object");
        let item_node = &ty.nodes[item];
        if ty.children[item].is_empty() && item_node.size >= 0 {
            let size = item_node.size as usize;
            if item_node.meta_flags & ALIGN_FLAG == 0 {
                r.bytes(
                    count
                        .checked_mul(size)
                        .context("array larger than the object")?,
                )?;
            } else {
                // Each item is padded, not the array as a whole.
                for _ in 0..count {
                    r.bytes(size)?;
                    r.align4();
                }
            }
        } else {
            for _ in 0..count {
                read_value(r, ty, item, depth + 1)?;
            }
        }
        Value::Other
    } else if children.is_empty() {
        let size = usize::try_from(node.size).context("field without a size")?;
        match size {
            1 => Value::Int(i64::from(r.u8()?)),
            2 => Value::Int(i64::from(r.i16()?)),
            4 => Value::Int(i64::from(r.i32()?)),
            8 => Value::Int(r.i64()?),
            _ => {
                r.bytes(size)?;
                Value::Other
            }
        }
    } else {
        let mut fields = Vec::with_capacity(children.len());
        for &child in children {
            fields.push(read_value(r, ty, child, depth + 1)?);
        }
        Value::Struct(fields)
    };
    if node.meta_flags & ALIGN_FLAG != 0 {
        r.align4();
    }
    Ok(value)
}

/// A GUID as Unity writes it in `.meta` files: stored with the two hex digits of each byte swapped.
fn guid_text(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{:x}{:x}", b & 0xf, b >> 4))
        .collect()
}

/// Reads values from a byte slice, checking every access.
struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    little_endian: bool,
}

impl<'a> Reader<'a> {
    const fn new(data: &'a [u8], little_endian: bool) -> Self {
        Self {
            data,
            pos: 0,
            little_endian,
        }
    }

    const fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn bytes(&mut self, len: usize) -> anyhow::Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(len)
            .filter(|&end| end <= self.data.len())
            .ok_or_else(|| anyhow!("unexpected end of the file"))?;
        let bytes = &self.data[self.pos..end];
        self.pos = end;
        Ok(bytes)
    }

    fn array<const N: usize>(&mut self) -> anyhow::Result<[u8; N]> {
        let mut bytes: [u8; N] = self.bytes(N)?.try_into()?;
        if !self.little_endian {
            bytes.reverse();
        }
        Ok(bytes)
    }

    const fn align4(&mut self) {
        self.pos = self.pos.next_multiple_of(4);
    }

    fn u8(&mut self) -> anyhow::Result<u8> {
        Ok(self.bytes(1)?[0])
    }

    fn u16(&mut self) -> anyhow::Result<u16> {
        self.array().map(u16::from_le_bytes)
    }

    fn i16(&mut self) -> anyhow::Result<i16> {
        self.array().map(i16::from_le_bytes)
    }

    fn u32(&mut self) -> anyhow::Result<u32> {
        self.array().map(u32::from_le_bytes)
    }

    fn i32(&mut self) -> anyhow::Result<i32> {
        self.array().map(i32::from_le_bytes)
    }

    fn u64(&mut self) -> anyhow::Result<u64> {
        self.array().map(u64::from_le_bytes)
    }

    fn i64(&mut self) -> anyhow::Result<i64> {
        self.array().map(i64::from_le_bytes)
    }

    /// A count or index: an `i32` that must not be negative.
    fn count(&mut self) -> anyhow::Result<usize> {
        let value = self.i32()?;
        usize::try_from(value).map_err(|_| anyhow!("negative count {value}"))
    }

    fn c_string(&mut self) -> anyhow::Result<&'a [u8]> {
        let rest = &self.data[self.pos.min(self.data.len())..];
        let len = rest
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| anyhow!("unterminated string"))?;
        let text = self.bytes(len)?;
        self.pos += 1;
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guids_are_written_as_in_meta_files() {
        let stored = [
            0xc9, 0xd8, 0x67, 0xab, 0xb3, 0xc8, 0x4a, 0x55, 0xb9, 0xe3, 0xb2, 0x15, 0x30, 0xac,
            0x95, 0x38,
        ];
        assert_eq!(guid_text(&stored), "9c8d76ba3b8ca4559b3e2b5103ca5983");
    }

    #[test]
    fn short_or_unknown_data_is_an_error() {
        assert!(SerializedFile::parse(&[]).is_err());
        assert!(SerializedFile::parse(&[0; 64]).is_err());
    }

    #[test]
    fn truncated_files_are_an_error() {
        let data = include_bytes!("test_data/EditorUserBuildSettings-6000.6-profile.asset");
        for len in [100, data.len() / 2, data.len() - 1] {
            assert!(SerializedFile::parse(&data[..len]).is_err(), "{len}");
        }
    }
}
