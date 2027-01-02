use std::{
    error::Error,
    fs,
    io::{Error as IoError, ErrorKind},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

const COLUMNS: usize = 64;
const ROWS: usize = 33;
const SLOTS: usize = 16;
const MAP_NAMES: [&str; 2] = ["level-one.tmj", "level-two.tmj"];
const TILE_PIXELS: f64 = 16.0;
const PIXELS_PER_UNIT: f64 = 320.0;
const PLAYER_HALF_EXTENT: f64 = 0.14;
const MAX_SPAWN_X: f64 =
    (COLUMNS as f64 / 2.0) * TILE_PIXELS / PIXELS_PER_UNIT - PLAYER_HALF_EXTENT;
const RESPAWN_Y: f64 = -1.05;

type ImportError = Box<dyn Error>;

#[derive(Deserialize)]
struct TiledMap {
    orientation: String,
    infinite: bool,
    width: usize,
    height: usize,
    tilewidth: f64,
    tileheight: f64,
    tilesets: Vec<TilesetRef>,
    layers: Vec<Layer>,
}

#[derive(Deserialize)]
struct TilesetRef {
    firstgid: u32,
    source: String,
}

#[derive(Deserialize)]
struct Layer {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    x: f64,
    #[serde(default)]
    y: f64,
    #[serde(default)]
    offsetx: f64,
    #[serde(default)]
    offsety: f64,
    #[serde(default)]
    width: usize,
    #[serde(default)]
    height: usize,
    #[serde(default)]
    data: Vec<u8>,
    #[serde(default)]
    objects: Vec<Object>,
}

#[derive(Deserialize)]
struct Point {
    x: f64,
    y: f64,
}

#[derive(Deserialize)]
struct Object {
    name: String,
    #[serde(flatten)]
    origin: Point,
    #[serde(default)]
    width: f64,
    #[serde(default)]
    height: f64,
    #[serde(default)]
    rotation: f64,
    #[serde(default)]
    point: bool,
    polyline: Option<[Point; 2]>,
    #[serde(default)]
    properties: Vec<Property>,
    #[serde(flatten)]
    extra: serde_json::Map<String, Value>,
}

#[derive(Deserialize)]
struct Property {
    name: String,
    value: f64,
}

#[derive(Clone, Copy, Debug, Serialize)]
struct Bounds {
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
}

#[derive(Debug, Serialize)]
struct LevelV1 {
    id: usize,
    background: Vec<u8>,
    solids: Vec<u8>,
    exit: Bounds,
    checkpoint: Bounds,
    platform: Bounds,
    platform_travel_x: f64,
    slope: [[f64; 2]; 2],
    spawns: [[f64; 2]; SLOTS],
}

#[derive(Debug, Serialize)]
struct ExportV1 {
    version: u32,
    levels: Vec<LevelV1>,
}

fn invalid(message: impl Into<String>) -> ImportError {
    IoError::new(ErrorKind::InvalidData, message.into()).into()
}

fn world_point(x: f64, y: f64) -> [f64; 2] {
    [(x - 512.0) / PIXELS_PER_UNIT, (256.0 - y) / PIXELS_PER_UNIT]
}

impl Object {
    fn rectangle(&self) -> Result<Bounds, ImportError> {
        if self.point || self.polyline.is_some() || self.width <= 0.0 || self.height <= 0.0 {
            return Err(invalid(format!("{} must be a rectangle", self.name)));
        }
        let [min_x, max_y] = world_point(self.origin.x, self.origin.y);
        let [max_x, min_y] = world_point(self.origin.x + self.width, self.origin.y + self.height);
        if min_x >= max_x || min_y >= max_y {
            return Err(invalid(format!("{} has degenerate bounds", self.name)));
        }
        Ok(Bounds {
            min_x,
            min_y,
            max_x,
            max_y,
        })
    }
}

impl Bounds {
    fn valid_on_wire(self, delta_x: f64) -> bool {
        ((self.min_x + delta_x) as f32) < ((self.max_x + delta_x) as f32)
            && (self.min_y as f32) < (self.max_y as f32)
    }
}

fn import_tiled(bytes: &[u8]) -> Result<LevelV1, ImportError> {
    let map: TiledMap = serde_json::from_slice(bytes)?;
    if map.orientation != "orthogonal"
        || map.infinite
        || map.width != COLUMNS
        || map.height != ROWS
        || map.tilewidth != TILE_PIXELS
        || map.tileheight != TILE_PIXELS
        || !matches!(map.tilesets.as_slice(), [t] if t.firstgid == 1 && t.source == "terrain.tsj")
        || map.layers.len() != 3
    {
        return Err(invalid(
            "expected a finite 64×33 orthogonal map with 16 px tiles, terrain.tsj and three layers",
        ));
    }

    let layer = |name, kind| {
        map.layers
            .iter()
            .find(|layer| {
                layer.name == name
                    && layer.kind == kind
                    && [layer.x, layer.y, layer.offsetx, layer.offsety] == [0.0; 4]
            })
            .ok_or_else(|| invalid(format!("missing or offset {name} layer")))
    };
    let cells = |name, allowed: fn(u8) -> bool| {
        let tiles = layer(name, "tilelayer")?;
        if tiles.width != COLUMNS
            || tiles.height != ROWS
            || tiles.data.len() != COLUMNS * ROWS
            || !tiles.data.iter().copied().all(allowed)
        {
            return Err(invalid(format!("bad dimensions or tile IDs in {name}")));
        }
        Ok(tiles.data.clone())
    };
    let geometry = layer("Geometry", "objectgroup")?;
    if geometry.objects.len() != SLOTS + 4 {
        return Err(invalid(
            "expected 16 spawns, Exit, Checkpoint, MovingPlatform and Slope",
        ));
    }
    let mut objects = std::collections::HashMap::new();
    for object in &geometry.objects {
        if object.rotation != 0.0
            || ["gid", "template", "text", "ellipse", "polygon", "capsule"]
                .iter()
                .any(|key| object.extra.contains_key(*key))
            || [
                object.origin.x,
                object.origin.y,
                object.width,
                object.height,
            ]
            .iter()
            .any(|value| value.abs() > 320_000.0)
            || (object.name != "MovingPlatform" && !object.properties.is_empty())
            || objects.insert(object.name.as_str(), object).is_some()
        {
            return Err(invalid(format!(
                "unsupported or duplicate object {}",
                object.name
            )));
        }
    }

    let required = |name: &str| {
        objects
            .get(name)
            .copied()
            .ok_or_else(|| invalid(format!("missing object {name}")))
    };
    let mut spawns = [[0.0; 2]; SLOTS];
    for (slot, spawn) in spawns.iter_mut().enumerate() {
        let object = required(&format!("Spawn{slot:02}"))?;
        if !object.point || object.polyline.is_some() || object.width != 0.0 || object.height != 0.0
        {
            return Err(invalid(format!("{} must be a point", object.name)));
        }
        let [x, y] = world_point(object.origin.x, object.origin.y);
        if x.abs() > MAX_SPAWN_X || y <= RESPAWN_Y {
            return Err(invalid(format!(
                "{} lies outside the playable spawn bounds",
                object.name
            )));
        }
        *spawn = [x, y];
    }

    let slope_object = required("Slope")?;
    let Some(points) = &slope_object.polyline else {
        return Err(invalid("Slope must be a two-point polyline"));
    };
    if slope_object.point
        || points
            .iter()
            .any(|p| p.x.abs() > 320_000.0 || p.y.abs() > 320_000.0)
    {
        return Err(invalid("invalid Slope points"));
    }
    let mut slope = points.each_ref().map(|point| {
        world_point(
            slope_object.origin.x + point.x,
            slope_object.origin.y + point.y,
        )
    });
    slope.sort_by(|left, right| left[0].total_cmp(&right[0]));
    if (slope[0][0] as f32) >= (slope[1][0] as f32) {
        return Err(invalid(
            "Slope needs two different X coordinates at network precision",
        ));
    }

    let platform = required("MovingPlatform")?;
    let [travel] = platform.properties.as_slice() else {
        return Err(invalid("MovingPlatform needs a numeric travel_px property"));
    };
    if travel.name != "travel_px" || travel.value.abs() > 320_000.0 {
        return Err(invalid("invalid MovingPlatform travel_px"));
    }

    let level = LevelV1 {
        id: 0,
        background: cells("Background", |tile| matches!(tile, 0 | 4))?,
        solids: cells("Solids", |tile| tile <= 3)?,
        exit: required("Exit")?.rectangle()?,
        checkpoint: required("Checkpoint")?.rectangle()?,
        platform: platform.rectangle()?,
        platform_travel_x: travel.value / PIXELS_PER_UNIT,
        slope,
        spawns,
    };
    if !level.exit.valid_on_wire(0.0) || !level.checkpoint.valid_on_wire(0.0) {
        return Err(invalid(
            "Exit and Checkpoint must have positive dimensions at network precision",
        ));
    }
    // Match the server's moving-platform cycle and rounding before encoding each snapshot.
    if !(0..80).all(|tick| {
        let phase = f64::from(tick) / 40.0;
        let delta = level.platform_travel_x * (1.0 - (phase - 1.0).abs());
        level.platform.valid_on_wire(delta)
    }) {
        return Err(invalid(
            "MovingPlatform must have positive dimensions at network precision throughout its travel",
        ));
    }
    validate_tiles(&level)?;
    Ok(level)
}

fn validate_tiles(level: &LevelV1) -> Result<(), ImportError> {
    let mut tiles = level.solids.clone();
    let mut collider_count = 0;
    let mut exit_supported = false;
    for row in (0..ROWS).rev() {
        for column in 0..COLUMNS {
            if tiles[row * COLUMNS + column] == 0 {
                continue;
            }
            let right = (column..COLUMNS)
                .find(|&x| tiles[row * COLUMNS + x] == 0)
                .unwrap_or(COLUMNS);
            let top = (0..row)
                .rev()
                .find(|&y| tiles[y * COLUMNS + column..y * COLUMNS + right].contains(&0))
                .map_or(0, |y| y + 1);
            for y in top..=row {
                tiles[y * COLUMNS + column..y * COLUMNS + right].fill(0);
            }
            collider_count += 1;
            let [min_x, max_y] = world_point(column as f64 * TILE_PIXELS, top as f64 * TILE_PIXELS);
            let [max_x, min_y] =
                world_point(right as f64 * TILE_PIXELS, (row + 1) as f64 * TILE_PIXELS);
            exit_supported |=
                max_y == level.exit.min_y && min_x <= level.exit.min_x && max_x >= level.exit.max_x;
            if level.spawns.iter().any(|[x, y]| {
                *x > min_x - PLAYER_HALF_EXTENT
                    && *x < max_x + PLAYER_HALF_EXTENT
                    && *y > min_y - PLAYER_HALF_EXTENT
                    && *y < max_y + PLAYER_HALF_EXTENT
            }) {
                return Err(invalid("spawn intersects a solid tile"));
            }
        }
    }
    if collider_count > 64 || !exit_supported {
        return Err(invalid(
            "Exit must sit on a solid platform and there may be at most 64 merged colliders",
        ));
    }
    Ok(())
}

fn export_levels(paths: &[PathBuf]) -> Result<Vec<u8>, ImportError> {
    let levels = paths
        .iter()
        .enumerate()
        .map(|(index, path)| {
            let mut level = import_tiled(&fs::read(path)?)
                .map_err(|error| invalid(format!("{}: {error}", path.display())))?;
            level.id = index + 1;
            Ok(level)
        })
        .collect::<Result<Vec<_>, ImportError>>()?;
    let mut bytes = serde_json::to_vec(&ExportV1 { version: 1, levels })?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn validate_tileset(path: &Path) -> Result<(), ImportError> {
    let terrain: Value = serde_json::from_slice(&fs::read(path)?)?;
    let expected = serde_json::json!({
        "type": "tileset", "image": "../textures/terrain.png", "imagewidth": 64,
        "imageheight": 16, "tilewidth": 16, "tileheight": 16, "tilecount": 4,
        "columns": 4,
    });
    let properties_match = expected
        .as_object()
        .expect("tileset properties")
        .iter()
        .all(|(key, value)| terrain.get(key) == Some(value));
    let has_atlas_offsets = ["spacing", "margin"].iter().any(|key| {
        terrain
            .get(key)
            .is_some_and(|value| value.as_u64() != Some(0))
    });
    if !properties_match || has_atlas_offsets || terrain.get("tileoffset").is_some() {
        return Err(invalid(
            "terrain.tsj must reference the original four-tile atlas",
        ));
    }
    Ok(())
}

fn main() -> Result<(), ImportError> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut maps = root.join("integration/game/resources/maps");
    let mut output = root.join("examples/server/levels/platformer.v1.json");
    let mut check = false;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--check") => check = true,
            Some("--maps") => {
                maps = args
                    .next()
                    .ok_or_else(|| invalid("--maps requires a directory"))?
                    .into()
            }
            Some("--output") => {
                output = args
                    .next()
                    .ok_or_else(|| invalid("--output requires a file"))?
                    .into()
            }
            _ => {
                return Err(invalid(
                    "usage: import-platformer [--check] [--maps DIR] [--output FILE]",
                ));
            }
        }
    }
    validate_tileset(&maps.join("terrain.tsj"))?;
    let paths = MAP_NAMES.map(|name| maps.join(name));
    let bytes = export_levels(&paths)?;
    if fs::read(&output).is_ok_and(|existing| existing == bytes) {
        return Ok(());
    }
    if check {
        return Err(invalid(
            "platformer export is missing or stale; run make import-levels",
        ));
    }
    let temporary = output.with_extension(format!("json.{}.tmp", std::process::id()));
    fs::write(&temporary, bytes)?;
    if let Err(error) = fs::rename(&temporary, &output) {
        let _ = fs::remove_file(temporary);
        return Err(error.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOLDEN: &[u8] = include_bytes!("../../../examples/server/levels/platformer.v1.json");

    fn test_map() -> Value {
        let mut solids = vec![0; COLUMNS * ROWS];
        solids[31 * COLUMNS..].fill(1);
        let mut objects = vec![
            serde_json::json!({"name":"Exit","x":600,"y":448,"width":64,"height":48}),
            serde_json::json!({"name":"Checkpoint","x":320,"y":256,"width":16,"height":16}),
            serde_json::json!({"name":"MovingPlatform","x":400,"y":320,"width":32,"height":16,
                "properties":[{"name":"travel_px","value":-48}]}),
            serde_json::json!({"name":"Slope","x":320,"y":400,"polyline":[{"x":0,"y":0},{"x":32,"y":-16}]}),
        ];
        for slot in 0..SLOTS {
            objects.push(serde_json::json!({
                "name":format!("Spawn{slot:02}"),"x":256 + slot * 32,"y":128,"point":true,
            }));
        }
        serde_json::json!({
            "orientation":"orthogonal","infinite":false,"width":COLUMNS,"height":ROWS,
            "tilewidth":16,"tileheight":16,"tilesets":[{"firstgid":1,"source":"terrain.tsj"}],
            "layers":[
                {"name":"Background","type":"tilelayer","width":COLUMNS,"height":ROWS,"data":vec![0; COLUMNS * ROWS]},
                {"name":"Solids","type":"tilelayer","width":COLUMNS,"height":ROWS,"data":solids},
                {"name":"Geometry","type":"objectgroup","objects":objects},
            ]
        })
    }

    #[test]
    fn both_maps_match_the_export_loaded_by_go() {
        let maps =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../integration/game/resources/maps");
        let actual = export_levels(&MAP_NAMES.map(|name| maps.join(name))).unwrap();
        assert_eq!(actual, GOLDEN);
    }

    #[test]
    fn moving_platform_objects_change_the_exported_geometry() {
        let mut map = test_map();
        let objects = map["layers"][2]["objects"].as_array_mut().unwrap();
        let platform = objects
            .iter_mut()
            .find(|object| object["name"] == "MovingPlatform")
            .unwrap();
        platform["x"] = serde_json::json!(platform["x"].as_f64().unwrap() + TILE_PIXELS);
        let before = import_tiled(&serde_json::to_vec(&test_map()).unwrap()).unwrap();
        let after = import_tiled(&serde_json::to_vec(&map).unwrap()).unwrap();
        assert!((after.platform.min_x - before.platform.min_x - 0.05).abs() < 1e-9);
        assert_eq!(after.solids, before.solids);
    }

    #[test]
    fn rejects_flipped_tiles_and_unsupported_exit() {
        let mut map = test_map();
        map["layers"][1]["data"][0] = serde_json::json!(0x80000002_u32);
        assert!(import_tiled(&serde_json::to_vec(&map).unwrap()).is_err());
        let mut map = test_map();
        map["layers"][2]["objects"][0]["y"] = serde_json::json!(0.0);
        assert!(
            import_tiled(&serde_json::to_vec(&map).unwrap())
                .unwrap_err()
                .to_string()
                .contains("Exit")
        );
    }

    #[test]
    fn rejects_spawn_below_the_respawn_threshold() {
        let mut map = test_map();
        map["layers"][2]["objects"][4]["x"] = serde_json::json!(512.0);
        map["layers"][2]["objects"][4]["y"] = serde_json::json!(640.0);
        let error = import_tiled(&serde_json::to_vec(&map).unwrap())
            .unwrap_err()
            .to_string();
        assert!(error.contains("Spawn00"), "{error}");
    }

    #[test]
    fn rejects_geometry_that_collapses_at_wire_precision() {
        let map = test_map();
        let mut checkpoint = map.clone();
        checkpoint["layers"][2]["objects"][1]["width"] = serde_json::json!(0.000001);
        let mut slope = map.clone();
        slope["layers"][2]["objects"][3]["polyline"][1]["x"] = serde_json::json!(0.000001);
        let mut platform = map;
        platform["layers"][2]["objects"][2]["x"] = serde_json::json!(512.0);
        platform["layers"][2]["objects"][2]["width"] = serde_json::json!(0.000001);
        assert!(
            Bounds {
                min_x: 0.0,
                min_y: 0.0,
                max_x: 0.000001 / PIXELS_PER_UNIT,
                max_y: 1.0
            }
            .valid_on_wire(0.0)
        );
        for (invalid_map, object_name) in [
            (checkpoint, "Checkpoint"),
            (slope, "Slope"),
            (platform, "MovingPlatform"),
        ] {
            let error = import_tiled(&serde_json::to_vec(&invalid_map).unwrap())
                .unwrap_err()
                .to_string();
            assert!(error.contains(object_name), "{error}");
        }
    }
}
