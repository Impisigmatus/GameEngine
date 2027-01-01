//! Import the finite orthogonal subset of Tiled's JSON map format.

use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

mod cache;
pub use cache::{
    TILED_CHUNK_SIZE, TiledCache, TiledCacheError, TiledChunk, TiledDiff, TiledWindow,
    TiledWindowTiming,
};

use crate::{Aabb2, DocumentError, SpriteFrame, TileLayer, TileSet, Tilemap, Vec2};

#[derive(Clone, Copy, Debug)]
pub struct TiledImportOptions {
    /// Position of world zero in Tiled pixels.
    pub origin_px: Vec2,
    pub pixels_per_unit: f32,
}

impl TiledImportOptions {
    fn point(self, x: f64, y: f64) -> Vec2 {
        let scale = f64::from(self.pixels_per_unit);
        Vec2::new(
            ((x - f64::from(self.origin_px.x)) / scale) as f32,
            ((f64::from(self.origin_px.y) - y) / scale) as f32,
        )
    }
}

impl Default for TiledImportOptions {
    fn default() -> Self {
        Self {
            origin_px: Vec2::ZERO,
            pixels_per_unit: 1.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum TiledProperty {
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
}

pub type TiledProperties = BTreeMap<String, TiledProperty>;

#[derive(Clone, Debug)]
pub struct TiledLayer {
    pub id: u32,
    pub name: String,
    pub visible: bool,
    pub properties: TiledProperties,
    /// Row-major one-based atlas indices, including cells on hidden tile layers.
    pub cells: Option<Vec<u8>>,
    pub objects: Vec<TiledObject>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TiledShape {
    Point(Vec2),
    Rectangle(Aabb2),
    Segment([Vec2; 2]),
}

#[derive(Clone, Debug)]
pub struct TiledObject {
    pub id: u32,
    pub name: String,
    pub class: String,
    pub visible: bool,
    pub properties: TiledProperties,
    pub shape: TiledShape,
}

#[derive(Debug)]
pub struct TiledMap {
    pub tilemap: Tilemap,
    pub tileset: TileSet,
    pub image_path: PathBuf,
    /// Dimensions declared in the TSJ. Consumers should check the loaded PNG.
    pub image_size: (u32, u32),
    pub properties: TiledProperties,
    pub layers: Vec<TiledLayer>,
    pub colliders: Vec<Aabb2>,
    pub slopes: Vec<[Vec2; 2]>,
    pub shadow_occluders: Vec<Aabb2>,
}

#[derive(Deserialize)]
struct Map {
    orientation: String,
    #[serde(default)]
    infinite: bool,
    #[serde(default)]
    renderorder: Option<String>,
    width: u32,
    height: u32,
    tilewidth: u32,
    tileheight: u32,
    tilesets: [TilesetRef; 1],
    layers: Vec<Layer>,
    #[serde(default)]
    properties: Vec<Property>,
}

#[derive(Deserialize)]
struct TilesetRef {
    firstgid: u32,
    source: PathBuf,
}

#[derive(Deserialize)]
struct Atlas {
    image: PathBuf,
    imagewidth: u32,
    imageheight: u32,
    tilewidth: u32,
    tileheight: u32,
    tilecount: u8,
    columns: u32,
    #[serde(default)]
    spacing: u32,
    #[serde(default)]
    margin: u32,
    #[serde(default)]
    tiles: Vec<Value>,
    tileoffset: Option<Value>,
    transparentcolor: Option<String>,
}

#[derive(Deserialize)]
struct Layer {
    id: u32,
    name: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default = "visible")]
    visible: bool,
    #[serde(default)]
    properties: Vec<Property>,
    width: Option<u32>,
    height: Option<u32>,
    data: Option<Vec<u32>>,
    #[serde(default)]
    objects: Vec<Value>,
    #[serde(default)]
    x: f64,
    #[serde(default)]
    y: f64,
    #[serde(default)]
    offsetx: f64,
    #[serde(default)]
    offsety: f64,
    opacity: Option<f64>,
    parallaxx: Option<f64>,
    parallaxy: Option<f64>,
    tintcolor: Option<String>,
    mode: Option<String>,
}

#[derive(Deserialize)]
struct Object {
    id: u32,
    #[serde(default)]
    name: String,
    #[serde(default)]
    class: String,
    #[serde(rename = "type", default)]
    legacy_class: String,
    x: f64,
    y: f64,
    #[serde(default)]
    width: f64,
    #[serde(default)]
    height: f64,
    #[serde(default)]
    rotation: f64,
    #[serde(default = "visible")]
    visible: bool,
    #[serde(default)]
    point: bool,
    #[serde(default)]
    ellipse: bool,
    #[serde(default)]
    capsule: bool,
    polygon: Option<Value>,
    gid: Option<u32>,
    template: Option<Value>,
    text: Option<Value>,
    polyline: Option<[PixelPoint; 2]>,
    #[serde(default)]
    properties: Vec<Property>,
}

#[derive(Deserialize)]
struct PixelPoint {
    x: f64,
    y: f64,
}

#[derive(Deserialize)]
struct Property {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    value: Value,
}

fn visible() -> bool {
    true
}

fn diagnostic(path: &Path, field: impl Into<String>, reason: impl ToString) -> DocumentError {
    DocumentError {
        file: path.into(),
        field: field.into(),
        reason: reason.to_string(),
    }
}

fn decode<T: DeserializeOwned>(path: &Path, bytes: &[u8]) -> Result<T, DocumentError> {
    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    let parsed = serde_path_to_error::deserialize(&mut deserializer)
        .map_err(|error| diagnostic(path, error.path().to_string(), error.inner()))?;
    deserializer
        .end()
        .map_err(|error| diagnostic(path, "$", error))?;
    Ok(parsed)
}

fn properties(
    path: &Path,
    field: &str,
    raw: Vec<Property>,
) -> Result<TiledProperties, DocumentError> {
    let mut result = BTreeMap::new();
    for property in raw {
        let value = match property.kind.as_str() {
            "bool" => property.value.as_bool().map(TiledProperty::Bool),
            "int" => property.value.as_i64().map(TiledProperty::Int),
            "float" => property.value.as_f64().map(TiledProperty::Float),
            "string" => property
                .value
                .as_str()
                .map(|value| TiledProperty::String(value.into())),
            _ => None,
        };
        let error = |reason| {
            diagnostic(
                path,
                format!("{field}.properties[{:?}]", property.name),
                reason,
            )
        };
        let value = value.ok_or_else(|| error("unsupported property type or mismatched value"))?;
        if matches!(property.name.as_str(), "solid" | "casts_shadow")
            && !matches!(value, TiledProperty::Bool(_))
        {
            return Err(error("geometry role must be a boolean"));
        }
        if result.insert(property.name.clone(), value).is_some() {
            return Err(error("duplicate property"));
        }
    }
    Ok(result)
}

fn enabled(properties: &TiledProperties, key: &str) -> bool {
    properties.get(key) == Some(&TiledProperty::Bool(true))
}

impl TiledMap {
    /// Import a map and the external tileset named by its single tileset reference.
    /// The caller supplies both byte buffers. Paths are used for diagnostics and
    /// for resolving the atlas image relative to the tileset file.
    pub fn from_json(
        path: &Path,
        tmj: &[u8],
        tsj: &[u8],
        options: TiledImportOptions,
    ) -> Result<Self, DocumentError> {
        Self::import(path, tmj, tsj, options).map(|(map, _)| map)
    }

    fn import(
        path: &Path,
        tmj: &[u8],
        tsj: &[u8],
        options: TiledImportOptions,
    ) -> Result<(Self, (u32, u32)), DocumentError> {
        let map: Map = decode(path, tmj)?;
        if map.orientation != "orthogonal"
            || map.infinite
            || map
                .renderorder
                .as_deref()
                .is_some_and(|order| order != "right-down")
        {
            return Err(diagnostic(
                path,
                "$",
                "expected a finite, right-down orthogonal map",
            ));
        }
        if !options.origin_px.is_finite()
            || !options.pixels_per_unit.is_finite()
            || options.pixels_per_unit <= 0.0
        {
            return Err(diagnostic(path, "$", "invalid world origin or pixel scale"));
        }
        let [reference] = map.tilesets;
        if reference.firstgid != 1 || reference.source.extension().is_none_or(|ext| ext != "tsj") {
            return Err(diagnostic(
                path,
                "tilesets[0]",
                "expected an external TSJ with firstgid 1",
            ));
        }
        let tsj_path = path.with_file_name(reference.source);
        let atlas: Atlas = decode(&tsj_path, tsj)?;
        let tileset = atlas.frames(&tsj_path, (map.tilewidth, map.tileheight))?;
        let image_path = tsj_path.with_file_name(&atlas.image);
        let map_properties = properties(path, "$", map.properties)?;
        let world_point = |x, y| options.point(x, y);
        let origin = world_point(0.0, 0.0);
        let tile_size =
            Vec2::new(map.tilewidth as f32, map.tileheight as f32) / options.pixels_per_unit;
        let count = map
            .width
            .checked_mul(map.height)
            .filter(|&count| count > 0)
            .ok_or_else(|| diagnostic(path, "$", "invalid map dimensions"))?
            as usize;

        let mut tile_layers = Vec::new();
        let mut layers = Vec::new();
        let mut colliders = Vec::new();
        let mut slopes = Vec::new();
        let mut shadow_occluders = Vec::new();
        let mut layer_ids = HashSet::new();
        let mut object_ids = HashSet::new();
        for (index, layer) in map.layers.into_iter().enumerate() {
            let field = format!("layers[{index}]");
            if layer.id == 0 || !layer_ids.insert(layer.id) {
                return Err(diagnostic(path, &field, "zero or duplicate layer ID"));
            }
            if [layer.x, layer.y, layer.offsetx, layer.offsety] != [0.0; 4]
                || layer.opacity.unwrap_or(1.0) != 1.0
                || layer.parallaxx.unwrap_or(1.0) != 1.0
                || layer.parallaxy.unwrap_or(1.0) != 1.0
                || layer.tintcolor.is_some()
                || layer.mode.as_deref().is_some_and(|mode| mode != "normal")
            {
                return Err(diagnostic(
                    path,
                    &field,
                    "unsupported layer transform or visual effect",
                ));
            }
            let mut imported = TiledLayer {
                id: layer.id,
                name: layer.name,
                visible: layer.visible,
                properties: properties(path, &field, layer.properties)?,
                cells: None,
                objects: Vec::new(),
            };
            let solid = enabled(&imported.properties, "solid");
            let shadow = enabled(&imported.properties, "casts_shadow");
            match layer.kind.as_str() {
                "tilelayer" => {
                    let data = layer
                        .data
                        .filter(|cells| {
                            cells.len() == count
                                && layer.width == Some(map.width)
                                && layer.height == Some(map.height)
                        })
                        .ok_or_else(|| {
                            diagnostic(path, &field, "expected a full-size array of tile GIDs")
                        })?;
                    let cells = data
                        .into_iter()
                        .enumerate()
                        .map(|(index, gid)| {
                            if gid & 0xF000_0000 != 0 || gid > u32::from(atlas.tilecount) {
                                return Err(diagnostic(
                                    path,
                                    format!("{field}.data[{index}]"),
                                    "invalid or transformed tile GID",
                                ));
                            }
                            Ok(gid as u8)
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    if solid || shadow {
                        let boxes =
                            rectangles(&cells, map.width as usize, map.height as usize, |x, y| {
                                world_point(
                                    (x as f64) * f64::from(map.tilewidth),
                                    (y as f64) * f64::from(map.tileheight),
                                )
                            })
                            .ok_or_else(|| {
                                diagnostic(path, &field, "tile bounds collapse at this world scale")
                            })?;
                        if solid {
                            colliders.extend_from_slice(&boxes);
                        }
                        if shadow {
                            shadow_occluders.extend(boxes);
                        }
                    }
                    if layer.visible {
                        let order = i32::try_from(index)
                            .map_err(|error| diagnostic(path, &field, error))?;
                        tile_layers.push(TileLayer {
                            order,
                            cells: cells.clone(),
                        });
                    }
                    imported.cells = Some(cells);
                }
                "objectgroup" => {
                    for (index, raw) in layer.objects.into_iter().enumerate() {
                        let object_field = format!(
                            "{field}.objects[{index}] (id {}, name {})",
                            raw.get("id").unwrap_or(&Value::Null),
                            raw.get("name").unwrap_or(&Value::Null)
                        );
                        let object: Object =
                            serde_path_to_error::deserialize(raw).map_err(|error| {
                                diagnostic(
                                    path,
                                    format!("{object_field}.{}", error.path()),
                                    error.inner(),
                                )
                            })?;
                        if object.id == 0 || !object_ids.insert(object.id) {
                            return Err(diagnostic(
                                path,
                                &object_field,
                                "zero or duplicate object ID",
                            ));
                        }
                        let (object, object_solid, object_shadow) =
                            object.import(path, &object_field, &world_point, solid, shadow)?;
                        match object.shape {
                            TiledShape::Rectangle(bounds) => {
                                if object_solid {
                                    colliders.push(bounds);
                                }
                                if object_shadow {
                                    shadow_occluders.push(bounds);
                                }
                            }
                            TiledShape::Segment(points) if object_solid => slopes.push(points),
                            _ => {}
                        }
                        imported.objects.push(object);
                    }
                }
                _ => return Err(diagnostic(path, &field, "expected a tile or object layer")),
            }
            layers.push(imported);
        }
        let tilemap = Tilemap::new(
            origin,
            tile_size,
            map.width,
            map.height,
            atlas.tilecount,
            tile_layers,
        )
        .map_err(|error| diagnostic(path, "$", error))?;
        if tilemap.bounds().is_none() {
            return Err(diagnostic(
                path,
                "$",
                "map bounds collapse at this world scale",
            ));
        }
        Ok((
            Self {
                tilemap,
                tileset,
                image_path,
                image_size: (atlas.imagewidth, atlas.imageheight),
                properties: map_properties,
                layers,
                colliders,
                slopes,
                shadow_occluders,
            },
            (map.tilewidth, map.tileheight),
        ))
    }
}

impl Atlas {
    fn frames(&self, path: &Path, tile_size: (u32, u32)) -> Result<TileSet, DocumentError> {
        if self.transparentcolor.is_some() {
            return Err(diagnostic(
                path,
                "transparentcolor",
                "use an alpha channel in the PNG instead of a transparent color key",
            ));
        }
        let invalid = || {
            diagnostic(
                path,
                "$",
                "expected a grid PNG atlas matching the map tile size",
            )
        };
        if self
            .image
            .extension()
            .is_none_or(|ext| !ext.eq_ignore_ascii_case("png"))
            || self.columns == 0
            || self.tilewidth == 0
            || self.tileheight == 0
            || (self.tilewidth, self.tileheight) != tile_size
            || self.tileoffset.is_some()
            || self.tiles.iter().any(|tile| {
                [
                    "animation",
                    "image",
                    "objectgroup",
                    "x",
                    "y",
                    "width",
                    "height",
                ]
                .iter()
                .any(|field| tile.get(field).is_some())
            })
        {
            return Err(invalid());
        }
        let position = |index: u32, tile: u32, limit: u32| {
            let start = u64::from(self.margin)
                + u64::from(index) * (u64::from(tile) + u64::from(self.spacing));
            (start + u64::from(tile) <= u64::from(limit)).then_some(start as u32)
        };
        let frames = (0..u32::from(self.tilecount))
            .map(|index| {
                Ok(SpriteFrame {
                    x: position(index % self.columns, self.tilewidth, self.imagewidth)
                        .ok_or_else(invalid)?,
                    y: position(index / self.columns, self.tileheight, self.imageheight)
                        .ok_or_else(invalid)?,
                    width: self.tilewidth,
                    height: self.tileheight,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        TileSet::new(frames).map_err(|error| diagnostic(path, "tilecount", error))
    }
}

impl Object {
    fn import(
        self,
        path: &Path,
        field: &str,
        point: &impl Fn(f64, f64) -> Vec2,
        layer_solid: bool,
        layer_shadow: bool,
    ) -> Result<(TiledObject, bool, bool), DocumentError> {
        let error = |reason| diagnostic(path, field, reason);
        if self.rotation != 0.0
            || self.ellipse
            || self.capsule
            || self.polygon.is_some()
            || self.gid.is_some()
            || self.template.is_some()
            || self.text.is_some()
        {
            return Err(error("unsupported object shape, template or transform"));
        }
        let properties = properties(path, field, self.properties)?;
        let role = |key, fallback| {
            properties
                .get(key)
                .map_or(fallback, |value| *value == TiledProperty::Bool(true))
        };
        let solid = role("solid", layer_solid);
        let shadow = role("casts_shadow", layer_shadow);
        let origin = point(self.x, self.y);
        if !origin.is_finite() {
            return Err(error("invalid object origin"));
        }
        let shape = if self.point {
            if solid || shadow || self.polyline.is_some() {
                return Err(error(
                    "point objects cannot define collision or shadow geometry",
                ));
            }
            TiledShape::Point(origin)
        } else if let Some(points) = self.polyline {
            let mut points = points.map(|p| point(self.x + p.x, self.y + p.y));
            if points[0].x > points[1].x {
                points.swap(0, 1);
            }
            if shadow || points.iter().any(|point| !point.is_finite()) || points[0].x >= points[1].x
            {
                return Err(error(
                    "expected a nonvertical slope without rectangular shadows",
                ));
            }
            TiledShape::Segment(points)
        } else {
            let end = point(self.x + self.width, self.y + self.height);
            TiledShape::Rectangle(
                Aabb2::new(Vec2::new(origin.x, end.y), Vec2::new(end.x, origin.y))
                    .ok_or_else(|| error("invalid rectangle bounds"))?,
            )
        };
        Ok((
            TiledObject {
                id: self.id,
                name: self.name,
                class: if self.class.is_empty() {
                    self.legacy_class
                } else {
                    self.class
                },
                visible: self.visible,
                properties,
                shape,
            },
            solid,
            shadow,
        ))
    }
}

fn rectangles(
    cells: &[u8],
    width: usize,
    height: usize,
    point: impl Fn(usize, usize) -> Vec2,
) -> Option<Vec<Aabb2>> {
    let mut covered = vec![false; cells.len()];
    let mut bounds = Vec::new();
    for row in (0..height).rev() {
        for col in 0..width {
            let free = |x: usize, y: usize| cells[y * width + x] != 0 && !covered[y * width + x];
            if !free(col, row) {
                continue;
            }
            let right = (col + 1..width).find(|&x| !free(x, row)).unwrap_or(width);
            let mut top = row;
            while top > 0 && (col..right).all(|x| free(x, top - 1)) {
                top -= 1;
            }
            for y in top..=row {
                covered[y * width + col..y * width + right].fill(true);
            }
            let left_bottom = point(col, row + 1);
            let right_top = point(right, top);
            bounds.push(Aabb2::new(left_bottom, right_top)?);
        }
    }
    Some(bounds)
}
