use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io::Write as _,
    path::Path,
    sync::Arc,
};

use serde::{
    Deserialize,
    de::{DeserializeOwned, IgnoredAny},
};

use super::{
    DocumentError, SceneDocument, SceneError, SceneInstance, SceneNode, SceneNodeComponents,
    json::{canonical, decode, elements, member, members, validate_key},
    validate_indexed,
};
use crate::{Quat, Vec3, World};

const MAX_DEPTH: usize = 32;
const MAX_INSTANCES: usize = 4096;
const MAX_NODES: usize = 100_000;
const MAX_INSTANCE_ID: usize = 256;
const MAX_EXPANDED_BYTES: usize = 32 * 1024 * 1024;

#[derive(Deserialize)]
struct Header {
    version: u32,
}

#[derive(Deserialize)]
struct V2 {
    key: String,
    nodes: Vec<SceneNode<IgnoredAny>>,
}

#[derive(Deserialize)]
struct V3 {
    key: String,
    nodes: Vec<SceneNode<IgnoredAny>>,
    #[serde(default)]
    instances: Vec<Reference>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reference {
    id: String,
    prefab: String,
    #[serde(default)]
    parent: Option<String>,
    #[serde(default)]
    overrides: Vec<Override>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct TransformPatch {
    #[serde(default, deserialize_with = "present")]
    position: Option<Vec3>,
    #[serde(default, deserialize_with = "present")]
    rotation: Option<Quat>,
    #[serde(default, deserialize_with = "present")]
    scale: Option<Vec3>,
}

fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    parser: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(parser).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Override {
    #[serde(default)]
    instances: Vec<String>,
    node: String,
    #[serde(default)]
    local: TransformPatch,
    #[serde(default, rename = "data")]
    _data: Option<IgnoredAny>,
}

type Fields = Vec<(String, Box<[u8]>)>;

/// A scene or prefab source in the game's catalog. Parsing does not instantiate it.
pub struct SceneSource {
    source: Arc<Path>,
    key: String,
    nodes: Vec<SceneNode<IgnoredAny>>,
    data: Vec<Box<[u8]>>,
    instances: Vec<Reference>,
    patches: Vec<Vec<Fields>>,
    original: Box<[u8]>,
}

impl SceneSource {
    /// Read v1, v2 or v3 and bind the resource to its catalog key.
    pub fn from_json(
        source: &Path,
        bytes: &[u8],
        expected_key: &str,
    ) -> Result<Self, DocumentError> {
        let version = decode::<Header>(source, "$", bytes)?.version;
        let (nodes, instances) = match version {
            1 => (
                decode::<SceneDocument<IgnoredAny>>(source, "$", bytes)?.nodes,
                Vec::new(),
            ),
            2 => {
                let v2: V2 = decode(source, "$", bytes)?;
                check_key(source, &v2.key, expected_key)?;
                (v2.nodes, Vec::new())
            }
            3 => {
                let v3: V3 = decode(source, "$", bytes)?;
                check_key(source, &v3.key, expected_key)?;
                (v3.nodes, v3.instances)
            }
            version => {
                return Err(DocumentError::new(
                    source,
                    "version",
                    SceneError::Version(version),
                ));
            }
        };
        validate_key(source, expected_key)?;
        validate_nodes(source, &nodes)?;
        if nodes.len() > MAX_NODES || instances.len() > MAX_INSTANCES {
            return Err(DocumentError::new(
                source,
                "$",
                "source exceeds prefab limits",
            ));
        }
        let raw_nodes = member(source, "$", bytes, "nodes")?;
        let data = elements(source, "nodes", raw_nodes)?
            .into_iter()
            .enumerate()
            .map(|(index, raw)| {
                member(source, &format!("nodes[{index}]"), raw, "data").map(Into::into)
            })
            .collect::<Result<_, _>>()?;
        let mut ids = HashSet::new();
        for (index, reference) in instances.iter().enumerate() {
            if reference.id.trim().is_empty()
                || reference.id.len() > MAX_INSTANCE_ID
                || !ids.insert(reference.id.as_str())
            {
                return Err(DocumentError::new(
                    source,
                    format!("instances[{index}].id"),
                    "empty, oversized or duplicate instance ID",
                ));
            }
            validate_key(source, &reference.prefab).map_err(|error| {
                DocumentError::new(source, format!("instances[{index}].prefab"), error.reason)
            })?;
        }
        let patches = if instances.is_empty() {
            Vec::new()
        } else {
            read_patches(source, bytes)?
        };
        Ok(Self {
            source: source.into(),
            key: expected_key.into(),
            nodes,
            data,
            instances,
            patches,
            original: bytes.into(),
        })
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    /// Export v3 while preserving authored references, overrides and numeric literals.
    pub fn to_json(&self) -> Result<Vec<u8>, DocumentError> {
        let source = &self.source;
        let key = serde_json::to_string(&self.key)
            .map_err(|error| DocumentError::new(source, "key", error))?;
        let mut bytes = Vec::new();
        write!(
            bytes,
            "{{\n  \"version\": 3,\n  \"key\": {key},\n  \"nodes\": "
        )
        .expect("writing to a Vec is infallible");
        canonical(
            source,
            "nodes",
            member(source, "$", &self.original, "nodes")?,
            &mut bytes,
            0,
        )?;
        bytes.extend_from_slice(b",\n  \"instances\": ");
        if self.instances.is_empty() {
            bytes.extend_from_slice(b"[]");
        } else {
            canonical(
                source,
                "instances",
                member(source, "$", &self.original, "instances")?,
                &mut bytes,
                0,
            )?;
        }
        bytes.extend_from_slice(b"\n}\n");
        Ok(bytes)
    }

    /// Resolve and type-check the complete graph before creating an ECS world.
    pub fn resolve<T: DeserializeOwned>(
        &self,
        prefabs: &[SceneSource],
    ) -> Result<ResolvedScene<T>, DocumentError> {
        let mut catalog = HashMap::new();
        for prefab in prefabs {
            if prefab.key == self.key || catalog.insert(prefab.key.as_str(), prefab).is_some() {
                return Err(DocumentError::new(
                    &prefab.source,
                    "key",
                    "duplicate catalog key",
                ));
            }
        }
        let mut resolver = Resolver {
            catalog,
            active: vec![&self.key],
            addresses: HashMap::new(),
            flat: Vec::new(),
            count: 0,
            remaining_bytes: MAX_EXPANDED_BYTES,
        };
        resolver.expand(self, &Arc::from([]), None)?;
        let mut nodes = Vec::with_capacity(resolver.flat.len());
        let mut addresses = Vec::with_capacity(resolver.flat.len());
        let mut origins = Vec::with_capacity(resolver.flat.len());
        for flat in resolver.flat {
            let field = format!("nodes[{}].data", flat.index);
            let data = flat.data.decode(flat.source, &field)?;
            nodes.push(SceneNode {
                id: nodes.len().to_string(),
                parent: flat.parent.map(|id| id.to_string()),
                local: flat.local,
                data,
            });
            addresses.push((flat.path, flat.id));
            origins.push((flat.source, flat.index, flat.local_sources));
        }
        let order = validate_indexed(1, &nodes).map_err(|(index, error)| {
            if let Some(index) = index {
                let (source, original, overrides) = &origins[index];
                let local = nodes[index].local;
                let origin = if !local.position.is_finite() {
                    overrides[0].as_ref()
                } else if !local.rotation.is_finite() || !local.rotation.is_normalized() {
                    overrides[1].as_ref()
                } else if !local.scale.is_finite() {
                    overrides[2].as_ref()
                } else {
                    overrides.iter().rev().flatten().next()
                };
                if let Some(origin) = origin {
                    DocumentError::new(origin.source, &origin.field, error)
                } else {
                    DocumentError::new(source, format!("nodes[{original}].local"), error)
                }
            } else {
                DocumentError::new(&self.source, "nodes", error)
            }
        })?;
        Ok(ResolvedScene {
            document: SceneDocument { version: 1, nodes },
            addresses,
            order,
            sources: origins
                .into_iter()
                .map(|(source, _, _)| source.clone())
                .collect(),
        })
    }
}

/// A validated hierarchy ready to instantiate.
pub struct ResolvedScene<T> {
    pub(super) document: SceneDocument<T>,
    pub(super) order: Vec<usize>,
    pub(super) sources: Vec<Arc<Path>>,
    pub(super) addresses: Vec<(Arc<[String]>, String)>,
}

impl<T> ResolvedScene<T> {
    /// Build a separate world and publish no state if populating it fails.
    pub fn try_instantiate<E: From<SceneError>>(
        &self,
        populate: impl FnMut(&mut SceneNodeComponents<'_>, &T) -> Result<(), E>,
    ) -> Result<(World, SceneInstance), E> {
        let (world, mut instance) = self.document.try_instantiate(populate)?;
        let flat_ids = std::mem::take(&mut instance.nodes);
        for (index, (path, id)) in self.addresses.iter().enumerate() {
            let entity = flat_ids[&index.to_string()];
            if path.is_empty() {
                instance.nodes.insert(id.clone(), entity);
            } else {
                instance
                    .prefab_nodes
                    .entry(path.clone())
                    .or_default()
                    .insert(id.clone(), entity);
            }
        }
        Ok((world, instance))
    }
}

fn check_key(source: &Path, key: &str, expected: &str) -> Result<(), DocumentError> {
    if key == expected {
        Ok(())
    } else {
        Err(DocumentError::new(
            source,
            "key",
            "resource key differs from the catalog",
        ))
    }
}

fn validate_nodes<T>(source: &Path, nodes: &[SceneNode<T>]) -> Result<(), DocumentError> {
    validate_indexed(1, nodes).map_err(|(index, error)| {
        let field = match (index, &error) {
            (Some(index), SceneError::NodeId(_)) => format!("nodes[{index}].id"),
            (Some(index), SceneError::MissingParent { .. }) => format!("nodes[{index}].parent"),
            (Some(index), SceneError::Transform(_)) => format!("nodes[{index}].local"),
            _ => "nodes".to_owned(),
        };
        DocumentError::new(source, field, error)
    })?;
    Ok(())
}

fn read_patches(source: &Path, bytes: &[u8]) -> Result<Vec<Vec<Fields>>, DocumentError> {
    elements(
        source,
        "instances",
        member(source, "$", bytes, "instances")?,
    )?
    .into_iter()
    .enumerate()
    .map(|(index, raw)| {
        let field = format!("instances[{index}]");
        let entries = members(source, &field, raw)?;
        let Some((_, raw)) = entries.into_iter().find(|(name, _)| name == "overrides") else {
            return Ok(Vec::new());
        };
        let field = format!("{field}.overrides");
        elements(source, &field, raw)?
            .into_iter()
            .enumerate()
            .map(|(patch, raw)| {
                let field = format!("{field}[{patch}]");
                let entries = members(source, &field, raw)?;
                let Some((_, raw)) = entries.into_iter().find(|(name, _)| name == "data") else {
                    return Ok(Vec::new());
                };
                Ok(members(source, &format!("{field}.data"), raw)?
                    .into_iter()
                    .map(|(name, raw)| (name, raw.into()))
                    .collect())
            })
            .collect()
    })
    .collect()
}

struct Origin<'a> {
    source: &'a Path,
    field: String,
}

struct Property<'a> {
    raw: &'a [u8],
    origin: Option<Origin<'a>>,
}

enum Data<'a> {
    Original(&'a [u8]),
    Patched(BTreeMap<String, Property<'a>>),
}

impl<'a> Data<'a> {
    fn patch(
        &mut self,
        source: &'a Path,
        field: &str,
        name: &str,
        value: &'a [u8],
    ) -> Result<(), DocumentError> {
        if let Self::Original(raw) = self {
            let mut fields = BTreeMap::new();
            for (key, raw) in members(source, field, raw)? {
                if fields.insert(key, Property { raw, origin: None }).is_some() {
                    return Err(DocumentError::new(
                        source,
                        field,
                        "duplicate member in base data",
                    ));
                }
            }
            *self = Self::Patched(fields);
        }
        let Self::Patched(fields) = self else {
            unreachable!()
        };
        let prior = fields
            .get_mut(name)
            .ok_or_else(|| DocumentError::new(source, field, "unknown data property"))?;
        *prior = Property {
            raw: value,
            origin: Some(Origin {
                source,
                field: field.into(),
            }),
        };
        Ok(())
    }

    fn decode<T: DeserializeOwned>(&self, source: &Path, field: &str) -> Result<T, DocumentError> {
        match self {
            Self::Original(raw) => decode(source, field, raw),
            Self::Patched(fields) => {
                let mut bytes = vec![b'{'];
                for (index, (key, value)) in fields.iter().enumerate() {
                    if index > 0 {
                        bytes.push(b',');
                    }
                    serde_json::to_writer(&mut bytes, key)
                        .map_err(|error| DocumentError::new(source, field, error))?;
                    bytes.push(b':');
                    bytes.extend_from_slice(value.raw);
                }
                bytes.push(b'}');
                decode(source, field, &bytes).map_err(|error| {
                    let relative = error
                        .field
                        .strip_prefix(field)
                        .and_then(|path| path.strip_prefix('.'));
                    let origin = relative.and_then(|relative| {
                        fields
                            .iter()
                            .filter_map(|(name, value)| {
                                let suffix = relative.strip_prefix(name)?;
                                if !suffix.is_empty() && !suffix.starts_with(['.', '[']) {
                                    return None;
                                }
                                Some((name.len(), value.origin.as_ref(), suffix))
                            })
                            .max_by_key(|(length, _, _)| *length)
                    });
                    if let Some((_, Some(origin), suffix)) = origin {
                        DocumentError::new(
                            origin.source,
                            format!("{}{suffix}", origin.field),
                            error.reason,
                        )
                    } else {
                        error
                    }
                })
            }
        }
    }
}

struct Flat<'a> {
    source: &'a Arc<Path>,
    index: usize,
    path: Arc<[String]>,
    id: String,
    parent: Option<usize>,
    local: crate::Transform,
    local_sources: [Option<Origin<'a>>; 3],
    data: Data<'a>,
}

struct Resolver<'a> {
    catalog: HashMap<&'a str, &'a SceneSource>,
    active: Vec<&'a str>,
    addresses: HashMap<Arc<[String]>, HashMap<&'a str, usize>>,
    flat: Vec<Flat<'a>>,
    count: usize,
    remaining_bytes: usize,
}

impl<'a> Resolver<'a> {
    fn expand(
        &mut self,
        doc: &'a SceneSource,
        path: &Arc<[String]>,
        attachment: Option<usize>,
    ) -> Result<(), DocumentError> {
        let start = self.flat.len();
        if start + doc.nodes.len() > MAX_NODES {
            return Err(DocumentError::new(
                &doc.source,
                "nodes",
                "resolved node limit exceeded",
            ));
        }
        let ids: HashMap<_, _> = doc
            .nodes
            .iter()
            .enumerate()
            .map(|(index, node)| (node.id.as_str(), start + index))
            .collect();
        for (index, (node, data)) in doc.nodes.iter().zip(&doc.data).enumerate() {
            self.charge(
                node.id.len().saturating_add(data.len()),
                &doc.source,
                "nodes",
            )?;
            self.flat.push(Flat {
                source: &doc.source,
                index,
                path: Arc::clone(path),
                id: node.id.clone(),
                local: node.local,
                local_sources: [None, None, None],
                parent: node
                    .parent
                    .as_deref()
                    .map_or(attachment, |parent| Some(ids[parent])),
                data: Data::Original(data),
            });
        }
        for (index, reference) in doc.instances.iter().enumerate() {
            let field = format!("instances[{index}].prefab");
            let key = reference.prefab.as_str();
            if self.active.contains(&key) {
                let chain = self
                    .active
                    .iter()
                    .copied()
                    .chain([key])
                    .collect::<Vec<_>>()
                    .join(" → ");
                return Err(DocumentError::new(
                    &doc.source,
                    field,
                    format!("prefab cycle: {chain}"),
                ));
            }
            if self.active.len() > MAX_DEPTH || self.count == MAX_INSTANCES {
                return Err(DocumentError::new(
                    &doc.source,
                    field,
                    "resolved prefab depth or instance limit exceeded",
                ));
            }
            let prefab = self.catalog.get(key).copied().ok_or_else(|| {
                DocumentError::new(&doc.source, &field, format!("unknown prefab {key:?}"))
            })?;
            let parent = match reference.parent.as_deref() {
                Some(parent) => Some(*ids.get(parent).ok_or_else(|| {
                    DocumentError::new(
                        &doc.source,
                        format!("instances[{index}].parent"),
                        "unknown local attachment node",
                    )
                })?),
                None => attachment,
            };
            let mut child = path.to_vec();
            child.push(reference.id.clone());
            let child: Arc<[_]> = child.into();
            self.count += 1;
            self.active.push(key);
            self.expand(prefab, &child, parent)?;
            self.active.pop();
            self.apply_overrides(doc, index, &child)?;
        }
        self.addresses.insert(Arc::clone(path), ids);
        Ok(())
    }

    fn charge(&mut self, bytes: usize, source: &Path, field: &str) -> Result<(), DocumentError> {
        self.remaining_bytes = self.remaining_bytes.checked_sub(bytes).ok_or_else(|| {
            DocumentError::new(source, field, "resolved data byte limit exceeded")
        })?;
        Ok(())
    }

    fn apply_overrides(
        &mut self,
        doc: &'a SceneSource,
        index: usize,
        path: &[String],
    ) -> Result<(), DocumentError> {
        let mut written = HashSet::new();
        for (number, patch) in doc.instances[index].overrides.iter().enumerate() {
            let field = format!("instances[{index}].overrides[{number}]");
            let mut target = path.to_vec();
            target.extend_from_slice(&patch.instances);
            let target = self
                .addresses
                .get(target.as_slice())
                .and_then(|nodes| nodes.get(patch.node.as_str()))
                .copied()
                .ok_or_else(|| {
                    DocumentError::new(
                        &doc.source,
                        format!("{field}.node"),
                        "unknown override target",
                    )
                })?;
            for (_, raw) in &doc.patches[index][number] {
                self.charge(raw.len(), &doc.source, &field)?;
            }
            let flat = &mut self.flat[target];
            let mut claim = |group, property: &str| {
                if written.insert((target, group, property.to_owned())) {
                    Ok(())
                } else {
                    Err(DocumentError::new(
                        &doc.source,
                        &field,
                        format!("duplicate override for {group}.{property}"),
                    ))
                }
            };
            if let Some(position) = patch.local.position {
                claim("local", "position")?;
                flat.local.position = position;
                flat.local_sources[0] = Some(Origin {
                    source: &doc.source,
                    field: format!("{field}.local.position"),
                });
            }
            if let Some(rotation) = patch.local.rotation {
                claim("local", "rotation")?;
                flat.local.rotation = rotation;
                flat.local_sources[1] = Some(Origin {
                    source: &doc.source,
                    field: format!("{field}.local.rotation"),
                });
            }
            if let Some(scale) = patch.local.scale {
                claim("local", "scale")?;
                flat.local.scale = scale;
                flat.local_sources[2] = Some(Origin {
                    source: &doc.source,
                    field: format!("{field}.local.scale"),
                });
            }
            for (name, raw) in &doc.patches[index][number] {
                claim("data", name)?;
                flat.data
                    .patch(&doc.source, &format!("{field}.data[{name:?}]"), name, raw)?;
            }
        }
        Ok(())
    }
}
