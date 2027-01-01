use std::{
    collections::BTreeMap,
    io::Write as _,
    path::{Path, PathBuf},
};

use serde::{
    Deserialize,
    de::{DeserializeOwned, IgnoredAny},
};

use super::{PrefabDocument, SceneDocument, SceneError, SceneNode, validate_indexed};

/// An error in a level, scene or prefab file, with a path to the offending field.
#[derive(Debug, thiserror::Error)]
#[error("{file:?} → {field} → {reason}")]
pub struct DocumentError {
    pub file: PathBuf,
    pub field: String,
    pub reason: String,
}

impl DocumentError {
    pub(super) fn new(file: &Path, field: impl Into<String>, reason: impl ToString) -> Self {
        Self {
            file: file.into(),
            field: field.into(),
            reason: reason.to_string(),
        }
    }
}

#[derive(Deserialize)]
struct Header {
    version: u32,
}

#[derive(Deserialize)]
struct Keyed<T> {
    key: String,
    nodes: Vec<SceneNode<T>>,
}

fn join_field(base: &str, field: &str) -> String {
    match (base, field) {
        (base, "" | ".") => base.to_owned(),
        ("$", field) => field.to_owned(),
        (base, field) if field.starts_with('[') => format!("{base}{field}"),
        (base, field) => format!("{base}.{field}"),
    }
}

pub(super) fn decode<'a, T: Deserialize<'a>>(
    source: &Path,
    base: &str,
    bytes: &'a [u8],
) -> Result<T, DocumentError> {
    let mut parser = serde_json::Deserializer::from_slice(bytes);
    let value = serde_path_to_error::deserialize(&mut parser).map_err(|error| {
        let reason = error.inner().to_string();
        let mut field = join_field(base, &error.path().to_string());
        // Serde reports a required or duplicate member at the enclosing object.
        if let Some(member) = reason
            .strip_prefix("missing field `")
            .or_else(|| reason.strip_prefix("duplicate field `"))
            .and_then(|message| message.split_once('`'))
            .map(|(member, _)| member)
        {
            field = join_field(&field, member);
        }
        DocumentError::new(source, field, reason)
    })?;
    parser
        .end()
        .map_err(|error| DocumentError::new(source, base, error))?;
    Ok(value)
}

pub(super) fn validate_key(source: &Path, key: &str) -> Result<(), DocumentError> {
    if key.is_empty()
        || !key.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':' | b'/')
        })
        || key.split('/').any(|part| matches!(part, "" | "." | ".."))
    {
        return Err(DocumentError::new(
            source,
            "key",
            "invalid stable resource key",
        ));
    }
    Ok(())
}

fn read_nodes<T: DeserializeOwned>(
    source: &Path,
    bytes: &[u8],
    key: &str,
) -> Result<Vec<SceneNode<T>>, DocumentError> {
    let version = decode::<Header>(source, "$", bytes)?.version;
    let nodes = match version {
        1 => decode::<SceneDocument<T>>(source, "$", bytes)?.nodes,
        2 => {
            let file = decode::<Keyed<T>>(source, "$", bytes)?;
            if file.key != key {
                return Err(DocumentError::new(
                    source,
                    "key",
                    "resource key differs from the catalog",
                ));
            }
            file.nodes
        }
        version => {
            return Err(DocumentError::new(
                source,
                "version",
                SceneError::Version(version),
            ));
        }
    };
    validate_key(source, key)?;
    validate_indexed(1, &nodes).map_err(|(index, error)| {
        let field = match (index, &error) {
            (Some(index), SceneError::NodeId(_)) => format!("nodes[{index}].id"),
            (Some(index), SceneError::MissingParent { .. }) => format!("nodes[{index}].parent"),
            (Some(index), SceneError::Transform(_)) => format!("nodes[{index}].local"),
            _ => "nodes".to_owned(),
        };
        DocumentError::new(source, field, error)
    })?;

    Ok(nodes)
}

// Walk validated JSON spans using Serde's token reader. Keeping source spans
// lets the exporter copy number literals without enabling a global number mode.
fn take_json<'a, T: Deserialize<'a>>(
    file: &Path,
    field: &str,
    text: &mut &'a [u8],
) -> Result<(T, &'a [u8]), DocumentError> {
    *text = text.trim_ascii_start();
    let mut reader = serde_json::Deserializer::from_slice(text).into_iter::<T>();
    let value = reader
        .next()
        .ok_or_else(|| DocumentError::new(file, field, "missing JSON value"))?
        .map_err(|error| DocumentError::new(file, field, error))?;
    let (value_text, rest) = text.split_at(reader.byte_offset());
    *text = rest.trim_ascii_start();
    Ok((value, value_text))
}

pub(super) fn members<'a>(
    file: &Path,
    field: &str,
    raw: &'a [u8],
) -> Result<Vec<(String, &'a [u8])>, DocumentError> {
    let mut text = raw
        .trim_ascii_start()
        .strip_prefix(b"{")
        .ok_or_else(|| DocumentError::new(file, field, "expected a JSON object"))?
        .trim_ascii_start();
    let mut values = Vec::new();
    while !text.starts_with(b"}") {
        let (key, _) = take_json::<String>(file, field, &mut text)?;
        text = text
            .strip_prefix(b":")
            .ok_or_else(|| DocumentError::new(file, field, "expected ':' after object member"))?;
        let (_, value) = take_json::<IgnoredAny>(file, field, &mut text)?;
        values.push((key, value));
        if let Some(rest) = text.strip_prefix(b",") {
            text = rest.trim_ascii_start();
        } else {
            break;
        }
    }
    Ok(values)
}

pub(super) fn elements<'a>(
    file: &Path,
    field: &str,
    raw: &'a [u8],
) -> Result<Vec<&'a [u8]>, DocumentError> {
    let mut text = raw
        .trim_ascii_start()
        .strip_prefix(b"[")
        .ok_or_else(|| DocumentError::new(file, field, "expected a JSON array"))?
        .trim_ascii_start();
    let mut values = Vec::new();
    while !text.starts_with(b"]") {
        let (_, value) = take_json::<IgnoredAny>(file, field, &mut text)?;
        values.push(value);
        if let Some(rest) = text.strip_prefix(b",") {
            text = rest.trim_ascii_start();
        } else {
            break;
        }
    }
    Ok(values)
}

pub(super) fn member<'a>(
    file: &Path,
    field: &str,
    raw: &'a [u8],
    name: &str,
) -> Result<&'a [u8], DocumentError> {
    members(file, field, raw)?
        .into_iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
        .ok_or_else(|| DocumentError::new(file, join_field(field, name), "missing JSON member"))
}

pub(super) fn canonical(
    file: &Path,
    field: &str,
    raw: &[u8],
    output: &mut Vec<u8>,
    depth: usize,
) -> Result<(), DocumentError> {
    if depth >= 128 {
        return Err(DocumentError::new(
            file,
            field,
            "JSON nesting exceeds 128 levels",
        ));
    }
    match raw.first() {
        Some(b'{') => {
            let mut fields = BTreeMap::new();
            for (key, value) in members(file, field, raw)? {
                if fields.insert(key.clone(), value).is_some() {
                    return Err(DocumentError::new(
                        file,
                        field,
                        format!("duplicate JSON member {key:?}"),
                    ));
                }
            }
            output.push(b'{');
            for (index, (key, value)) in fields.into_iter().enumerate() {
                if index > 0 {
                    output.push(b',');
                }
                serde_json::to_writer(&mut *output, &key)
                    .map_err(|error| DocumentError::new(file, field, error))?;
                output.push(b':');
                canonical(file, &format!("{field}[{key:?}]"), value, output, depth + 1)?;
            }
            output.push(b'}');
        }
        Some(b'[') => {
            output.push(b'[');
            for (index, value) in elements(file, field, raw)?.into_iter().enumerate() {
                if index > 0 {
                    output.push(b',');
                }
                canonical(file, &format!("{field}[{index}]"), value, output, depth + 1)?;
            }
            output.push(b']');
        }
        Some(b'"') => {
            let value: String = decode(file, field, raw)?;
            serde_json::to_writer(output, &value)
                .map_err(|error| DocumentError::new(file, field, error))?;
        }
        _ => output.extend_from_slice(raw),
    }
    Ok(())
}

fn export<T>(
    source: &Path,
    key: &str,
    nodes: &[SceneNode<T>],
    original: &[u8],
) -> Result<Vec<u8>, DocumentError> {
    let raw_nodes = member(source, "$", original, "nodes")?;
    let raw_nodes = elements(source, "nodes", raw_nodes)?;
    let mut output = Vec::new();
    let key =
        serde_json::to_string(key).map_err(|error| DocumentError::new(source, "key", error))?;
    write!(
        output,
        "{{\n  \"version\": 2,\n  \"key\": {key},\n  \"nodes\": ["
    )
    .expect("writing to a Vec is infallible");
    for (index, (node, raw)) in nodes.iter().zip(raw_nodes).enumerate() {
        let field = format!("nodes[{index}]");
        let encode_error = |error| DocumentError::new(source, &field, error);
        let id = serde_json::to_string(&node.id).map_err(encode_error)?;
        let parent = serde_json::to_string(&node.parent).map_err(encode_error)?;
        let local = serde_json::to_string(&node.local).map_err(encode_error)?;
        if index > 0 {
            output.push(b',');
        }
        write!(
            output,
            "\n    {{\"id\": {id}, \"parent\": {parent}, \"local\": {local}, \"data\": "
        )
        .expect("writing to a Vec is infallible");
        let data = member(source, &field, raw, "data")?;
        canonical(source, &join_field(&field, "data"), data, &mut output, 0)?;
        output.push(b'}');
    }
    output.extend_from_slice(if nodes.is_empty() {
        b"]\n}\n"
    } else {
        b"\n  ]\n}\n"
    });
    Ok(output)
}

/// Versioned file for a scene. The key is stable across file moves.
pub struct SceneFile<T> {
    source: PathBuf,
    key: String,
    document: SceneDocument<T>,
    original: Box<[u8]>,
}

impl<T> SceneFile<T> {
    /// Load v1 or v2. The catalog supplies the v1 key and verifies the v2 key.
    pub fn from_json(source: &Path, bytes: &[u8], expected_key: &str) -> Result<Self, DocumentError>
    where
        T: DeserializeOwned,
    {
        let nodes = read_nodes(source, bytes, expected_key)?;
        Ok(Self {
            source: source.into(),
            key: expected_key.into(),
            document: SceneDocument { version: 1, nodes },
            original: bytes.into(),
        })
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn document(&self) -> &SceneDocument<T> {
        &self.document
    }

    /// Export canonical v2 JSON, retaining original data fields and numeric literals.
    pub fn to_json(&self) -> Result<Vec<u8>, DocumentError> {
        export(
            &self.source,
            &self.key,
            &self.document.nodes,
            &self.original,
        )
    }
}

/// Versioned file for a prefab. Node IDs are scoped to the resource.
pub struct PrefabFile<T> {
    source: PathBuf,
    key: String,
    document: PrefabDocument<T>,
    original: Box<[u8]>,
}

impl<T> PrefabFile<T> {
    /// Load v1 or v2 using the prefab key supplied by the catalog.
    pub fn from_json(source: &Path, bytes: &[u8], expected_key: &str) -> Result<Self, DocumentError>
    where
        T: DeserializeOwned,
    {
        let nodes = read_nodes(source, bytes, expected_key)?;
        Ok(Self {
            source: source.into(),
            key: expected_key.into(),
            document: PrefabDocument { version: 1, nodes },
            original: bytes.into(),
        })
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn document(&self) -> &PrefabDocument<T> {
        &self.document
    }

    /// Export canonical v2 JSON, retaining original data fields and numeric literals.
    pub fn to_json(&self) -> Result<Vec<u8>, DocumentError> {
        export(
            &self.source,
            &self.key,
            &self.document.nodes,
            &self.original,
        )
    }
}
