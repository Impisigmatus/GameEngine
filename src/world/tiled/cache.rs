use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, Write},
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress, Status};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::{
    TiledImportOptions, TiledLayer, TiledMap, TiledObject, TiledProperties, TiledShape, enabled,
    rectangles,
};
use crate::{Aabb2, DocumentError, NavigationGrid, SpriteFrame, TileLayer, TileSet, Tilemap, Vec2};

pub const TILED_CHUNK_SIZE: u32 = 32;
const MAGIC: &[u8; 8] = b"GETILE\0\x01";
const HEADER_LIMIT: usize = 2 * 1024 * 1024;
const CHUNK_LIMIT: u32 = 262_144;
const LAYER_LIMIT: usize = 32;
const DIFF_LIMIT: usize = 100_000;
const INDEX_ENTRY_SIZE: usize = 16;

#[derive(Debug, Error)]
pub enum TiledCacheError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Source(#[from] DocumentError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("invalid tiled cache or diff: {0}")]
    Invalid(&'static str),
    #[error("map key or source revision does not match")]
    Revision,
}

type Result<T> = std::result::Result<T, TiledCacheError>;

#[derive(Serialize, Deserialize)]
struct Header {
    key: String,
    revision: String,
    width: u32,
    height: u32,
    origin_px: Vec2,
    pixels_per_unit: f32,
    tile_px: (u32, u32),
    image: PathBuf,
    image_size: (u32, u32),
    frames: Vec<[u32; 4]>,
    properties: TiledProperties,
    layers: Vec<Layer>,
}

#[derive(Serialize, Deserialize)]
struct Layer {
    id: u32,
    name: String,
    visible: bool,
    tile: bool,
    properties: TiledProperties,
    objects: Vec<Object>,
}

#[derive(Serialize, Deserialize)]
struct Object {
    id: u32,
    name: String,
    class: String,
    visible: bool,
    properties: TiledProperties,
    shape: Shape,
}

#[derive(Serialize, Deserialize)]
enum Shape {
    Point(Vec2),
    Rectangle(Vec2, Vec2),
    Segment([Vec2; 2]),
}

impl From<&TiledObject> for Object {
    fn from(object: &TiledObject) -> Self {
        Self {
            id: object.id,
            name: object.name.clone(),
            class: object.class.clone(),
            visible: object.visible,
            properties: object.properties.clone(),
            shape: match object.shape {
                TiledShape::Point(point) => Shape::Point(point),
                TiledShape::Rectangle(bounds) => Shape::Rectangle(bounds.min(), bounds.max()),
                TiledShape::Segment(points) => Shape::Segment(points),
            },
        }
    }
}

impl Object {
    fn into_runtime(self) -> Result<TiledObject> {
        let shape = match self.shape {
            Shape::Point(point) if point.is_finite() => TiledShape::Point(point),
            Shape::Rectangle(min, max) => TiledShape::Rectangle(
                Aabb2::new(min, max).ok_or(TiledCacheError::Invalid("invalid object rectangle"))?,
            ),
            Shape::Segment([start, end])
                if start.is_finite() && end.is_finite() && start.x < end.x =>
            {
                TiledShape::Segment([start, end])
            }
            _ => return Err(TiledCacheError::Invalid("invalid object shape")),
        };
        Ok(TiledObject {
            id: self.id,
            name: self.name,
            class: self.class,
            visible: self.visible,
            properties: self.properties,
            shape,
        })
    }
}

#[derive(Clone, Copy)]
struct Entry {
    offset: u64,
    length: u32,
    checksum: u32,
}

impl Entry {
    fn decode(bytes: &[u8]) -> Self {
        Self {
            offset: u64::from_le_bytes(bytes[..8].try_into().unwrap()),
            length: u32::from_le_bytes(bytes[8..12].try_into().unwrap()),
            checksum: u32::from_le_bytes(bytes[12..].try_into().unwrap()),
        }
    }

    fn write(self, file: &mut File) -> io::Result<()> {
        file.write_all(&self.offset.to_le_bytes())?;
        file.write_all(&self.length.to_le_bytes())?;
        file.write_all(&self.checksum.to_le_bytes())
    }
}

/// A validated cache index with an open file for on-demand chunk reads.
pub struct TiledCache {
    identity: Arc<()>,
    file: File,
    key: String,
    revision: String,
    width: u32,
    height: u32,
    transform: TiledImportOptions,
    tile_px: (u32, u32),
    tile_size: Vec2,
    image: PathBuf,
    image_size: (u32, u32),
    tileset: TileSet,
    tile_count: u8,
    properties: TiledProperties,
    layers: Vec<TiledLayer>,
    tile_layers: Vec<usize>,
    index: Vec<Entry>,
    compressed: Vec<u8>,
    decompressor: Decompress,
}

/// The original tile data for one rectangular chunk, including hidden layers.
pub struct TiledChunk {
    column: u32,
    row: u32,
    width: u32,
    height: u32,
    cells: Vec<u8>,
}

impl TiledChunk {
    pub fn coordinates(&self) -> (u32, u32) {
        (self.column, self.row)
    }
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Layers are stored consecutively in the order returned by `TiledCache::tile_layer_ids`.
    pub fn cells(&self) -> &[u8] {
        &self.cells
    }
}

fn grid(width: u32, height: u32) -> Result<(u32, u32, usize)> {
    let columns = width.div_ceil(TILED_CHUNK_SIZE);
    let rows = height.div_ceil(TILED_CHUNK_SIZE);
    let count = columns
        .checked_mul(rows)
        .filter(|count| (1..=CHUNK_LIMIT).contains(count))
        .ok_or(TiledCacheError::Invalid("invalid chunk grid size"))?;
    Ok((columns, rows, count as usize))
}

fn chunk_size(width: u32, height: u32, column: u32, row: u32) -> (u32, u32) {
    (
        (width - column * TILED_CHUNK_SIZE).min(TILED_CHUNK_SIZE),
        (height - row * TILED_CHUNK_SIZE).min(TILED_CHUNK_SIZE),
    )
}

fn validate_identity(key: &str, revision: &str) -> Result<()> {
    if key.trim().is_empty()
        || revision.trim().is_empty()
        || key.len() > 256
        || revision.len() > 256
    {
        return Err(TiledCacheError::Invalid("invalid source key or revision"));
    }
    Ok(())
}

impl TiledCache {
    /// Build and atomically replace a cache from the exact authored inputs.
    /// The caller assigns a revision and changes it whenever the source changes.
    pub fn export(
        path: &Path,
        key: &str,
        revision: &str,
        tmj: &[u8],
        tsj: &[u8],
        options: TiledImportOptions,
        output: &Path,
    ) -> Result<()> {
        validate_identity(key, revision)?;
        // Use a logical basename so relative atlas paths do not capture the workspace.
        let logical = path
            .file_name()
            .ok_or(TiledCacheError::Invalid("missing map filename"))?;
        let (mut map, tile_px) =
            TiledMap::import(Path::new(logical), tmj, tsj, options).map_err(|mut error| {
                error.file = path.with_file_name(error.file);
                error
            })?;
        let (width, height) = map.tilemap.dimensions();
        let image = std::mem::take(&mut map.image_path);
        if image.as_os_str().is_empty()
            || image
                .components()
                .any(|part| matches!(part, Component::Prefix(_) | Component::RootDir))
        {
            return Err(TiledCacheError::Invalid(
                "atlas path must be relative to the source map",
            ));
        }
        let (columns, rows, count) = grid(width, height)?;
        if map.layers.len() > LAYER_LIMIT {
            return Err(TiledCacheError::Invalid("too many layers"));
        }
        let header = Header {
            key: key.into(),
            revision: revision.into(),
            width,
            height,
            origin_px: options.origin_px,
            pixels_per_unit: options.pixels_per_unit,
            tile_px,
            image,
            image_size: map.image_size,
            frames: map
                .tileset
                .frames()
                .iter()
                .map(|f| [f.x, f.y, f.width, f.height])
                .collect(),
            properties: map.properties,
            layers: map
                .layers
                .iter()
                .map(|layer| Layer {
                    id: layer.id,
                    name: layer.name.clone(),
                    visible: layer.visible,
                    tile: layer.cells.is_some(),
                    properties: layer.properties.clone(),
                    objects: layer.objects.iter().map(Object::from).collect(),
                })
                .collect(),
        };
        let header = serde_json::to_vec(&header)?;
        if header.len() > HEADER_LIMIT {
            return Err(TiledCacheError::Invalid("metadata too large"));
        }
        let tile_layers: Vec<_> = map
            .layers
            .iter()
            .filter_map(|layer| layer.cells.as_deref())
            .collect();
        let mut entries = Vec::with_capacity(count);
        let mut source = Vec::new();
        let mut compressed = Vec::new();
        let mut compressor = Compress::new(Compression::fast(), true);
        atomic_write(output, |file| {
            file.write_all(MAGIC)?;
            file.write_all(&(header.len() as u32).to_le_bytes())?;
            file.write_all(&crc32fast::hash(&header).to_le_bytes())?;
            file.write_all(&header)?;
            file.seek(io::SeekFrom::Current((count * INDEX_ENTRY_SIZE) as i64))?;
            for row in 0..rows {
                for column in 0..columns {
                    let (w, h) = chunk_size(width, height, column, row);
                    source.clear();
                    for layer in &tile_layers {
                        for y in row * TILED_CHUNK_SIZE..row * TILED_CHUNK_SIZE + h {
                            let start =
                                y as usize * width as usize + (column * TILED_CHUNK_SIZE) as usize;
                            source.extend_from_slice(&layer[start..start + w as usize]);
                        }
                    }
                    compressed.clear();
                    compressed.reserve(source.len() + 128);
                    compressor.reset();
                    let status = compressor
                        .compress_vec(&source, &mut compressed, FlushCompress::Finish)
                        .map_err(|_| TiledCacheError::Invalid("compression failed"))?;
                    if status != Status::StreamEnd {
                        return Err(TiledCacheError::Invalid("compressed block exceeded limit"));
                    }
                    entries.push(Entry {
                        offset: file.stream_position()?,
                        length: compressed.len() as u32,
                        checksum: crc32fast::hash(&source),
                    });
                    file.write_all(&compressed)?;
                }
            }
            file.seek(io::SeekFrom::Start(16 + header.len() as u64))?;
            for entry in entries {
                entry.write(file)?;
            }
            Ok(())
        })
    }

    pub fn open(path: &Path, key: &str, revision: &str) -> Result<Self> {
        let mut file = File::open(path)?;
        let file_size = file.metadata()?.len();
        let mut prefix = [0; 16];
        file.read_exact(&mut prefix)?;
        if &prefix[..8] != MAGIC {
            return Err(TiledCacheError::Invalid("unsupported cache version"));
        }
        let size = u32::from_le_bytes(prefix[8..12].try_into().unwrap()) as usize;
        if size > HEADER_LIMIT {
            return Err(TiledCacheError::Invalid("metadata too large"));
        }
        let mut metadata = vec![0; size];
        file.read_exact(&mut metadata)?;
        if crc32fast::hash(&metadata) != u32::from_le_bytes(prefix[12..].try_into().unwrap()) {
            return Err(TiledCacheError::Invalid("metadata checksum mismatch"));
        }
        let header: Header = serde_json::from_slice(&metadata)?;
        if header.key != key || header.revision != revision {
            return Err(TiledCacheError::Revision);
        }
        validate_identity(key, revision)?;
        let (columns, _, count) = grid(header.width, header.height)?;
        let transform = TiledImportOptions {
            origin_px: header.origin_px,
            pixels_per_unit: header.pixels_per_unit,
        };
        let tile_size =
            Vec2::new(header.tile_px.0 as f32, header.tile_px.1 as f32) / transform.pixels_per_unit;
        let origin = transform.point(0.0, 0.0);
        let end = transform.point(
            f64::from(header.width) * f64::from(header.tile_px.0),
            f64::from(header.height) * f64::from(header.tile_px.1),
        );
        if header.layers.len() > LAYER_LIMIT
            || header.image.as_os_str().is_empty()
            || header.image.is_absolute()
            || header
                .image
                .components()
                .any(|c| matches!(c, Component::Prefix(_)))
            || !tile_size.is_finite()
            || tile_size.min_element() <= 0.0
            || Aabb2::new(Vec2::new(origin.x, end.y), Vec2::new(end.x, origin.y)).is_none()
        {
            return Err(TiledCacheError::Invalid("invalid cache layout"));
        }
        let mut layer_ids = HashSet::new();
        let mut object_ids = HashSet::new();
        let mut layers = Vec::with_capacity(header.layers.len());
        let mut tile_layers = Vec::new();
        for layer in header.layers {
            if layer.id == 0 || !layer_ids.insert(layer.id) {
                return Err(TiledCacheError::Invalid("invalid layer ID"));
            }
            if layer.tile {
                tile_layers.push(layers.len());
            }
            let objects = layer
                .objects
                .into_iter()
                .map(|object| {
                    if object.id == 0 || !object_ids.insert(object.id) {
                        return Err(TiledCacheError::Invalid("invalid object ID"));
                    }
                    object.into_runtime()
                })
                .collect::<Result<_>>()?;
            layers.push(TiledLayer {
                id: layer.id,
                name: layer.name,
                visible: layer.visible,
                properties: layer.properties,
                cells: None,
                objects,
            });
        }
        let tile_count = u8::try_from(header.frames.len())
            .map_err(|_| TiledCacheError::Invalid("too many atlas frames"))?;
        let frames = header
            .frames
            .into_iter()
            .map(|[x, y, width, height]| {
                if x.checked_add(width)
                    .is_none_or(|end| end > header.image_size.0)
                    || y.checked_add(height)
                        .is_none_or(|end| end > header.image_size.1)
                {
                    return Err(TiledCacheError::Invalid("atlas frame outside image"));
                }
                Ok(SpriteFrame {
                    x,
                    y,
                    width,
                    height,
                })
            })
            .collect::<Result<_>>()?;
        let tileset =
            TileSet::new(frames).map_err(|_| TiledCacheError::Invalid("invalid atlas frames"))?;
        let mut bytes = vec![0; count * INDEX_ENTRY_SIZE];
        file.read_exact(&mut bytes)?;
        let mut offset = file.stream_position()?;
        let mut index = Vec::with_capacity(count);
        for (i, encoded) in bytes.as_chunks::<INDEX_ENTRY_SIZE>().0.iter().enumerate() {
            let entry = Entry::decode(encoded);
            let (w, h) = chunk_size(
                header.width,
                header.height,
                i as u32 % columns,
                i as u32 / columns,
            );
            let maximum = w as usize * h as usize * tile_layers.len() + 128;
            if entry.offset != offset || entry.length == 0 || entry.length as usize > maximum {
                return Err(TiledCacheError::Invalid("invalid block index"));
            }
            offset = offset
                .checked_add(u64::from(entry.length))
                .filter(|end| *end <= file_size)
                .ok_or(TiledCacheError::Invalid("truncated block"))?;
            index.push(entry);
        }
        if offset != file_size {
            return Err(TiledCacheError::Invalid(
                "unexpected bytes after indexed blocks",
            ));
        }
        Ok(Self {
            identity: Arc::new(()),
            file,
            key: header.key,
            revision: header.revision,
            width: header.width,
            height: header.height,
            transform,
            tile_px: header.tile_px,
            tile_size,
            image: header.image,
            image_size: header.image_size,
            tileset,
            tile_count,
            properties: header.properties,
            layers,
            tile_layers,
            index,
            compressed: Vec::new(),
            decompressor: Decompress::new(true),
        })
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }
    pub fn image_path(&self) -> &Path {
        &self.image
    }
    pub fn image_size(&self) -> (u32, u32) {
        self.image_size
    }
    pub fn tileset(&self) -> &TileSet {
        &self.tileset
    }
    pub fn properties(&self) -> &TiledProperties {
        &self.properties
    }
    /// Layer metadata. Tile cells are loaded through `read_chunk`.
    pub fn layers(&self) -> &[TiledLayer] {
        &self.layers
    }
    pub fn tile_layer_ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.tile_layers.iter().map(|&index| self.layers[index].id)
    }

    pub fn read_chunk(&mut self, column: u32, row: u32) -> Result<TiledChunk> {
        let (columns, rows, _) = grid(self.width, self.height)?;
        if column >= columns || row >= rows {
            return Err(TiledCacheError::Invalid("chunk outside map"));
        }
        let entry = self.index[(row * columns + column) as usize];
        let (width, height) = chunk_size(self.width, self.height, column, row);
        let length = width as usize * height as usize * self.tile_layers.len();
        self.compressed.resize(entry.length as usize, 0);
        self.file.seek(io::SeekFrom::Start(entry.offset))?;
        self.file.read_exact(&mut self.compressed)?;
        // One sentinel byte permits the decoder to finish while still detecting overlong output.
        let mut cells = vec![0; length + 1];
        self.decompressor.reset(true);
        let status = self
            .decompressor
            .decompress(&self.compressed, &mut cells, FlushDecompress::Finish)
            .map_err(|_| TiledCacheError::Invalid("invalid compressed block"))?;
        if status != Status::StreamEnd
            || self.decompressor.total_out() != length as u64
            || self.decompressor.total_in() != u64::from(entry.length)
        {
            return Err(TiledCacheError::Invalid(
                "unexpected compressed block length",
            ));
        }
        cells.truncate(length);
        if crc32fast::hash(&cells) != entry.checksum
            || cells.iter().any(|&cell| cell > self.tile_count)
        {
            return Err(TiledCacheError::Invalid(
                "invalid block checksum or tile index",
            ));
        }
        Ok(TiledChunk {
            column,
            row,
            width,
            height,
            cells,
        })
    }

    fn point(&self, x: u32, y: u32) -> Vec2 {
        self.transform.point(
            f64::from(x) * f64::from(self.tile_px.0),
            f64::from(y) * f64::from(self.tile_px.1),
        )
    }
}

fn atomic_write(path: &Path, write: impl FnOnce(&mut File) -> Result<()>) -> Result<()> {
    static TICKET: AtomicU64 = AtomicU64::new(0);
    let ticket = TICKET.fetch_add(1, Ordering::Relaxed);
    let name = path
        .file_name()
        .ok_or(TiledCacheError::Invalid("missing output filename"))?;
    let mut temporary = name.to_os_string();
    temporary.push(format!(".{}.{ticket}.tmp", std::process::id()));
    let temporary = path.with_file_name(temporary);
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temporary)?;
    let result = write(&mut file).and_then(|()| file.sync_all().map_err(Into::into));
    drop(file);
    let result = result.and_then(|()| fs::rename(&temporary, path).map_err(Into::into));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[derive(Deserialize, Serialize)]
struct DiffFile {
    version: u32,
    key: String,
    revision: String,
    edits: Vec<Edit>,
}

#[derive(Deserialize, Serialize)]
struct Edit {
    layer: u32,
    x: u32,
    y: u32,
    tile: u8,
}

/// Sparse, versioned cell edits over one exact cache revision.
pub struct TiledDiff {
    key: String,
    revision: String,
    // Row and column first, allowing the window to skip unrelated edits.
    edits: BTreeMap<(u32, u32, u32), u8>,
}

impl TiledDiff {
    pub fn new(cache: &TiledCache) -> Self {
        Self {
            key: cache.key.clone(),
            revision: cache.revision.clone(),
            edits: BTreeMap::new(),
        }
    }

    pub fn from_json(bytes: &[u8], cache: &mut TiledCache) -> Result<Self> {
        if bytes.len() > HEADER_LIMIT * 4 {
            return Err(TiledCacheError::Invalid("diff too large"));
        }
        let file: DiffFile = serde_json::from_slice(bytes)?;
        if file.version != 1 || file.edits.len() > DIFF_LIMIT {
            return Err(TiledCacheError::Invalid("unsupported diff version or size"));
        }
        let mut diff = Self {
            key: file.key,
            revision: file.revision,
            edits: BTreeMap::new(),
        };
        diff.check(cache)?;
        let mut seen = HashSet::new();
        // Sort by chunk to validate each edited chunk once.
        let mut edits = file.edits;
        edits.sort_unstable_by_key(|edit| (edit.y / TILED_CHUNK_SIZE, edit.x / TILED_CHUNK_SIZE));
        let mut loaded = None;
        for edit in edits {
            if !seen.insert((edit.y, edit.x, edit.layer)) {
                return Err(TiledCacheError::Invalid("duplicate edit"));
            }
            let layer = cache.layer_for_edit(edit.layer, edit.x, edit.y, edit.tile)?;
            let coordinates = (edit.x / TILED_CHUNK_SIZE, edit.y / TILED_CHUNK_SIZE);
            if loaded.as_ref().map(TiledChunk::coordinates) != Some(coordinates) {
                loaded = Some(cache.read_chunk(coordinates.0, coordinates.1)?);
            }
            diff.record(edit, layer, loaded.as_ref().unwrap())?;
        }
        Ok(diff)
    }

    pub fn to_json(&self) -> Result<Vec<u8>> {
        Ok(serde_json::to_vec(&DiffFile {
            version: 1,
            key: self.key.clone(),
            revision: self.revision.clone(),
            edits: self
                .edits
                .iter()
                .map(|(&(y, x, layer), &tile)| Edit { layer, x, y, tile })
                .collect(),
        })?)
    }

    pub fn set_cell(
        &mut self,
        cache: &mut TiledCache,
        layer: u32,
        x: u32,
        y: u32,
        tile: u8,
    ) -> Result<()> {
        self.check(cache)?;
        let layer_index = cache.layer_for_edit(layer, x, y, tile)?;
        let chunk = cache.read_chunk(x / TILED_CHUNK_SIZE, y / TILED_CHUNK_SIZE)?;
        self.record(Edit { layer, x, y, tile }, layer_index, &chunk)
    }

    fn check(&self, cache: &TiledCache) -> Result<()> {
        if self.key != cache.key || self.revision != cache.revision {
            return Err(TiledCacheError::Revision);
        }
        Ok(())
    }

    fn record(&mut self, edit: Edit, layer: usize, chunk: &TiledChunk) -> Result<()> {
        let local = (edit.y % TILED_CHUNK_SIZE) * chunk.width + edit.x % TILED_CHUNK_SIZE;
        let base = chunk.cells[layer * (chunk.width * chunk.height) as usize + local as usize];
        let key = (edit.y, edit.x, edit.layer);
        if base == edit.tile {
            self.edits.remove(&key);
        } else {
            if self.edits.len() >= DIFF_LIMIT && !self.edits.contains_key(&key) {
                return Err(TiledCacheError::Invalid("too many edits"));
            }
            self.edits.insert(key, edit.tile);
        }
        Ok(())
    }
}

impl TiledCache {
    fn layer_for_edit(&self, layer: u32, x: u32, y: u32, tile: u8) -> Result<usize> {
        if x >= self.width || y >= self.height || tile > self.tile_count {
            return Err(TiledCacheError::Invalid(
                "invalid edit coordinates or tile index",
            ));
        }
        self.tile_layer_ids()
            .position(|id| id == layer)
            .ok_or(TiledCacheError::Invalid("edit refers to a non-tile layer"))
    }
}

type ChunkCoordinates = (u32, u32);

/// Active map window with resident base chunks and derived data.
pub struct TiledWindow {
    cache_identity: Arc<()>,
    chunks: BTreeMap<ChunkCoordinates, TiledChunk>,
    pub tilemap: Tilemap,
    pub colliders: Vec<Aabb2>,
    pub slopes: Vec<[Vec2; 2]>,
    pub shadow_occluders: Vec<Aabb2>,
    /// Tile occupancy and rectangular object blockers for the active window.
    pub navigation: NavigationGrid,
    pub timing: TiledWindowTiming,
}

#[derive(Clone, Copy, Debug)]
pub struct TiledWindowTiming {
    pub chunks_read: usize,
    pub read: std::time::Duration,
    pub preparation: std::time::Duration,
}

impl TiledWindow {
    pub fn new(
        cache: &mut TiledCache,
        center: (u32, u32),
        diff: Option<&TiledDiff>,
    ) -> Result<Self> {
        Self::prepare(cache, center, diff, None)
    }

    /// Retain the previous window if a disk read or any preparation step fails.
    pub fn update(
        &mut self,
        cache: &mut TiledCache,
        center: (u32, u32),
        diff: Option<&TiledDiff>,
    ) -> Result<()> {
        if !Arc::ptr_eq(&self.cache_identity, &cache.identity) {
            return Err(TiledCacheError::Invalid(
                "window belongs to a different open cache",
            ));
        }
        let mut next = Self::prepare(cache, center, diff, Some(&self.chunks))?;
        for coords in window_coordinates(cache, center)? {
            if let Some(chunk) = self.chunks.remove(&coords) {
                next.chunks.insert(coords, chunk);
            }
        }
        *self = next;
        Ok(())
    }

    fn prepare(
        cache: &mut TiledCache,
        center: ChunkCoordinates,
        diff: Option<&TiledDiff>,
        previous: Option<&BTreeMap<ChunkCoordinates, TiledChunk>>,
    ) -> Result<Self> {
        if let Some(diff) = diff {
            diff.check(cache)?;
        }
        let coordinates = window_coordinates(cache, center)?;
        let first = coordinates[0];
        let last = *coordinates.last().unwrap();
        let tile_x = first.0 * TILED_CHUNK_SIZE;
        let tile_y = first.1 * TILED_CHUNK_SIZE;
        let width = ((last.0 + 1) * TILED_CHUNK_SIZE).min(cache.width) - tile_x;
        let height = ((last.1 + 1) * TILED_CHUNK_SIZE).min(cache.height) - tile_y;
        let started = std::time::Instant::now();
        let mut chunks = BTreeMap::new();
        for &coords in &coordinates {
            if previous.is_none_or(|chunks| !chunks.contains_key(&coords)) {
                chunks.insert(coords, cache.read_chunk(coords.0, coords.1)?);
            }
        }
        let read = started.elapsed();
        let started = std::time::Instant::now();
        let cells = (width * height) as usize;
        let mut layers = vec![vec![0; cells]; cache.tile_layers.len()];
        for coords in coordinates {
            let chunk = chunks
                .get(&coords)
                .or_else(|| previous.and_then(|previous| previous.get(&coords)))
                .unwrap();
            let x = chunk.column * TILED_CHUNK_SIZE - tile_x;
            let y = chunk.row * TILED_CHUNK_SIZE - tile_y;
            let area = (chunk.width * chunk.height) as usize;
            for (layer, dst) in layers.iter_mut().enumerate() {
                for row in 0..chunk.height {
                    let source = layer * area + (row * chunk.width) as usize;
                    let dest = ((y + row) * width + x) as usize;
                    dst[dest..dest + chunk.width as usize]
                        .copy_from_slice(&chunk.cells[source..source + chunk.width as usize]);
                }
            }
        }
        if let Some(diff) = diff {
            for (&(y, x, id), &tile) in diff.edits.range((tile_y, 0, 0)..(tile_y + height, 0, 0)) {
                if (tile_x..tile_x + width).contains(&x) {
                    let layer = cache.layer_for_edit(id, x, y, tile)?;
                    layers[layer][((y - tile_y) * width + x - tile_x) as usize] = tile;
                }
            }
        }

        let point = |x: usize, y: usize| cache.point(tile_x + x as u32, tile_y + y as u32);
        let origin = point(0, 0);
        let end = point(width as usize, height as usize);
        let bounds = Aabb2::new(Vec2::new(origin.x, end.y), Vec2::new(end.x, origin.y)).ok_or(
            TiledCacheError::Invalid("window collapses at this world scale"),
        )?;
        let mut colliders = Vec::new();
        let mut slopes = Vec::new();
        let mut shadow_occluders = Vec::new();
        let mut costs = vec![1; cells];
        let mut visible_layers = Vec::new();
        for (&index, layer) in cache.tile_layers.iter().zip(layers) {
            let meta = &cache.layers[index];
            let solid = enabled(&meta.properties, "solid");
            let shadow = enabled(&meta.properties, "casts_shadow");
            if solid || shadow {
                let boxes = rectangles(&layer, width as usize, height as usize, point).ok_or(
                    TiledCacheError::Invalid("tile bounds collapse at this world scale"),
                )?;
                if solid {
                    for (cost, &tile) in costs.iter_mut().zip(&layer) {
                        if tile != 0 {
                            *cost = 0;
                        }
                    }
                    colliders.extend_from_slice(&boxes);
                }
                if shadow {
                    shadow_occluders.extend(boxes);
                }
            }
            if meta.visible {
                visible_layers.push(TileLayer {
                    order: index as i32,
                    cells: layer,
                });
            }
        }
        for layer in &cache.layers {
            let role = |object: &TiledObject, key| {
                if object.properties.contains_key(key) {
                    enabled(&object.properties, key)
                } else {
                    enabled(&layer.properties, key)
                }
            };
            for object in &layer.objects {
                match object.shape {
                    TiledShape::Rectangle(rect) if rect.overlaps(bounds) => {
                        if role(object, "solid") {
                            colliders.push(rect);
                            // Iterate only the cells intersecting the object's world bounds.
                            let x_end = (0..width)
                                .find(|&x| point(x as usize, 0).x >= rect.max().x)
                                .unwrap_or(width);
                            let x_start = (0..x_end)
                                .find(|&x| point(x as usize + 1, 0).x > rect.min().x)
                                .unwrap_or(x_end);
                            let y_end = (0..height)
                                .find(|&y| point(0, y as usize).y <= rect.min().y)
                                .unwrap_or(height);
                            let y_start = (0..y_end)
                                .find(|&y| point(0, y as usize + 1).y < rect.max().y)
                                .unwrap_or(y_end);
                            for y in y_start..y_end {
                                for x in x_start..x_end {
                                    let a = point(x as usize, y as usize);
                                    let b = point(x as usize + 1, y as usize + 1);
                                    if let Some(cell) =
                                        Aabb2::new(Vec2::new(a.x, b.y), Vec2::new(b.x, a.y))
                                        && cell.overlaps(rect)
                                    {
                                        costs[(y * width + x) as usize] = 0;
                                    }
                                }
                            }
                        }
                        if role(object, "casts_shadow") {
                            shadow_occluders.push(rect);
                        }
                    }
                    TiledShape::Segment([a, b])
                        if role(object, "solid")
                            && a.min(b).cmple(bounds.max()).all()
                            && bounds.min().cmple(a.max(b)).all() =>
                    {
                        slopes.push([a, b]);
                    }
                    _ => {}
                }
            }
        }
        let tilemap = Tilemap::new(
            origin,
            cache.tile_size,
            width,
            height,
            cache.tile_count,
            visible_layers,
        )
        .map_err(|_| TiledCacheError::Invalid("invalid window tilemap"))?;
        let navigation = NavigationGrid::new(width as usize, height as usize, costs)
            .ok_or(TiledCacheError::Invalid("invalid window navigation grid"))?;
        let timing = TiledWindowTiming {
            chunks_read: chunks.len(),
            read,
            preparation: started.elapsed(),
        };
        Ok(Self {
            cache_identity: cache.identity.clone(),
            chunks,
            tilemap,
            colliders,
            slopes,
            shadow_occluders,
            navigation,
            timing,
        })
    }
}

fn window_coordinates(
    cache: &TiledCache,
    center: ChunkCoordinates,
) -> Result<Vec<ChunkCoordinates>> {
    let (columns, rows, _) = grid(cache.width, cache.height)?;
    if center.0 >= columns || center.1 >= rows {
        return Err(TiledCacheError::Invalid("window center outside map"));
    }
    Ok((center.1.saturating_sub(1)..=(center.1 + 1).min(rows - 1))
        .flat_map(|row| {
            (center.0.saturating_sub(1)..=(center.0 + 1).min(columns - 1))
                .map(move |col| (col, row))
        })
        .collect())
}
