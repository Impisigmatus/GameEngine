use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Write},
    num::NonZeroU32,
    path::{Path, PathBuf},
};

use game_engine::{
    Inventory, InventoryCommand, InventoryGrid, ItemStack, TextRun, UiFrame, UiItem, UiPanel,
    UiRect, UiResponse, Vec2,
};
use serde::{Deserialize, Serialize};

use crate::network::protocol::InventoryCommand as WireCommand;
use crate::{
    level::Level,
    network::protocol::{InventoryOperation, InventoryState},
};

pub const SLOTS: usize = 8;
const COLUMNS: usize = 4;
pub const COIN: &str = "coin";
pub const LOOT: NonZeroU32 = NonZeroU32::new(3).unwrap();
pub type Error = Box<dyn std::error::Error>;

pub fn limit(id: &str) -> Option<NonZeroU32> {
    (id == COIN).then_some(NonZeroU32::new(16).unwrap())
}

pub fn decode(state: &InventoryState) -> io::Result<Inventory> {
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "invalid top-down inventory");
    let mut slots = vec![None; SLOTS];
    for slot in &state.slots {
        let target = slots.get_mut(slot.index as usize).ok_or_else(bad)?;
        if target.is_some() {
            return Err(bad());
        }
        *target = Some(ItemStack {
            id: slot.item_id.clone(),
            quantity: NonZeroU32::new(slot.quantity).ok_or_else(bad)?,
        });
    }
    Inventory::from_slots(slots, limit).map_err(|_| bad())
}

pub fn encode(sequence: u64, command: InventoryCommand) -> WireCommand {
    use InventoryCommand::{Merge, Move, Split, Swap};
    let (operation, from, to, quantity) = match command {
        Move { from, to } => (InventoryOperation::Move, from, to, 0),
        Swap { from, to } => (InventoryOperation::Swap, from, to, 0),
        Split { from, to, quantity } => (InventoryOperation::Split, from, to, quantity.get()),
        Merge { from, to } => (InventoryOperation::Merge, from, to, 0),
    };
    WireCommand {
        sequence,
        operation: operation as i32,
        source: from as u32,
        destination: to as u32,
        quantity,
    }
}

#[derive(Default)]
pub struct InventoryUi {
    pub open: bool,
    pub split: bool,
    pub selected: Option<usize>,
    pub response: UiResponse,
    pub grid: InventoryGrid,
    pub status: &'static str,
}

impl InventoryUi {
    pub fn activate(&mut self, inventory: &Inventory, to: usize) -> Option<InventoryCommand> {
        let slots = inventory.slots();
        let Some(from) = self.selected.take() else {
            if slots.get(to)?.is_some() {
                self.selected = Some(to);
            }
            return None;
        };
        if from == to {
            return None;
        }
        let source = slots.get(from)?.as_ref()?;
        let destination = slots.get(to)?;
        if std::mem::take(&mut self.split) {
            if destination.is_none()
                && let Some(quantity) = NonZeroU32::new(source.quantity.get() / 2)
            {
                return Some(InventoryCommand::Split { from, to, quantity });
            }
            self.status = "CANNOT SPLIT INTO THAT SLOT";
            return None;
        }
        Some(match destination {
            None => InventoryCommand::Move { from, to },
            Some(target)
                if target.id == source.id
                    && target
                        .quantity
                        .checked_add(source.quantity.get())
                        .is_some_and(|sum| Some(sum) <= limit(&source.id)) =>
            {
                InventoryCommand::Merge { from, to }
            }
            Some(_) => InventoryCommand::Swap { from, to },
        })
    }

    pub fn labels(inventory: &Inventory) -> Vec<String> {
        inventory
            .slots()
            .iter()
            .map(|slot| {
                slot.as_ref().map_or_else(
                    || "EMPTY".into(),
                    |stack| format!("{} X{}", stack.id.to_ascii_uppercase(), stack.quantity),
                )
            })
            .collect()
    }

    pub fn layout(&self, frame: &mut UiFrame<'_>, viewport: Vec2) -> Option<UiRect> {
        let size = (viewport - Vec2::splat(24.0)).min(Vec2::new(540.0, 205.0));
        if size.x < 32.0 || size.y < 90.0 {
            return None;
        }
        let origin = (viewport - size) * 0.5;
        frame.items.push(UiItem::Panel(UiPanel {
            rect: UiRect {
                position: origin,
                size,
            },
            color: [0.018, 0.035, 0.065, 0.98],
        }));
        let label = |text, y| {
            UiItem::Text(TextRun {
                text,
                position: origin + Vec2::new(10.0, y),
                scale: (size.x / 390.0).clamp(0.35, 1.5),
                color: [1.0; 4],
            })
        };
        frame.items.push(label("INVENTORY", 9.0));
        frame.items.push(label(
            if self.split {
                "SPLIT MODE / SELECT AN EMPTY SLOT"
            } else {
                "ARROWS / ENTER / CLICK / S SPLIT / I CLOSE"
            },
            size.y - 35.0,
        ));
        if !self.status.is_empty() {
            frame.items.push(label(self.status, size.y - 18.0));
        }
        Some(UiRect {
            position: origin + Vec2::new(10.0, 30.0),
            size: size - Vec2::new(20.0, 72.0),
        })
    }

    pub fn draw<'a>(&self, frame: &mut UiFrame<'a>, viewport: Vec2, labels: &'a [String]) {
        if let Some(bounds) = self.layout(frame, viewport) {
            self.grid
                .draw(frame, bounds, COLUMNS, labels, self.selected);
        }
    }

    pub fn update_grid(
        &mut self,
        input: &game_engine::InputState,
        viewport: Vec2,
        inventory: &Inventory,
    ) -> Option<usize> {
        let labels = Self::labels(inventory);
        let mut frame = UiFrame::default();
        self.draw(&mut frame, viewport, &labels);
        let (slot, response) = self.grid.update(input, &frame, COLUMNS, SLOTS);
        self.response = response;
        slot
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct LocalSave {
    version: u32,
    map: String,
    opened: Vec<String>,
    inventory: serde_json::Value,
}

pub fn config_dir() -> PathBuf {
    let directory = if cfg!(windows) {
        "APPDATA"
    } else {
        "XDG_CONFIG_HOME"
    };
    std::env::var_os(directory)
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("GameEngine")
}

/// Keep the same sidecar inode so competing processes always lock the same file.
pub(crate) struct SaveFile {
    path: PathBuf,
    map: String,
    _lock: File,
}

impl SaveFile {
    pub(crate) fn open(path: &Path, map: String) -> io::Result<Self> {
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let name = path.file_name().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected a top-down save filename",
            )
        })?;
        fs::create_dir_all(parent)?;
        let path = fs::canonicalize(parent)?.join(name);
        let path = match fs::canonicalize(&path) {
            Ok(resolved) => resolved,
            Err(error) if error.kind() == io::ErrorKind::NotFound => path,
            Err(error) => return Err(error),
        };
        let mut lock_path = path.clone().into_os_string();
        lock_path.push(".lock");
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;
        lock.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => {
                io::Error::new(io::ErrorKind::WouldBlock, "top-down save is already in use")
            }
            TryLockError::Error(error) => error,
        })?;
        Ok(Self {
            path,
            map,
            _lock: lock,
        })
    }

    pub(crate) fn load(&self, level: &Level) -> Result<(BTreeSet<String>, Inventory), Error> {
        load_local(&self.path, &self.map, level)
    }

    pub(crate) fn save(
        &self,
        opened: &BTreeSet<String>,
        inventory: &Inventory,
    ) -> Result<(), Error> {
        save_local(&self.path, &self.map, opened, inventory)
    }
}

/// Generated IDs already encode the generator version and seed. Map version 1
/// preserves the existing keys for both authored and generated worlds.
pub(crate) fn save_key(level: &Level, generated: bool) -> String {
    if generated && level.version == 1 {
        level.id.clone()
    } else {
        format!("{}-v{}", level.id, level.version)
    }
}

fn save_local(
    path: &Path,
    map: &str,
    opened: &BTreeSet<String>,
    inventory: &Inventory,
) -> Result<(), Error> {
    let document = LocalSave {
        version: 1,
        map: map.into(),
        opened: opened.iter().cloned().collect(),
        inventory: serde_json::from_slice(&inventory.to_json()?)?,
    };
    write_atomic(
        path,
        &serde_json::to_vec_pretty(&document)?,
        |temporary, path| fs::rename(temporary, path),
    )?;
    Ok(())
}

fn load_local(
    path: &Path,
    map: &str,
    level: &Level,
) -> Result<(BTreeSet<String>, Inventory), Error> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok((BTreeSet::new(), Inventory::new(SLOTS)));
        }
        Err(error) => return Err(error.into()),
    };
    decode_local(&bytes, map, level)
}

fn decode_local(
    bytes: &[u8],
    map: &str,
    level: &Level,
) -> Result<(BTreeSet<String>, Inventory), Error> {
    let document: LocalSave = serde_json::from_slice(bytes)?;
    let opened: BTreeSet<_> = document.opened.iter().cloned().collect();
    let inventory = Inventory::from_json(&serde_json::to_vec(&document.inventory)?, limit)?;
    if document.version != 1
        || document.map != map
        || opened.len() != document.opened.len()
        || !opened.iter().all(|id| level.has_chest(id))
        || inventory.slots().len() != SLOTS
    {
        return Err("invalid top-down save".into());
    }
    Ok((opened, inventory))
}

pub fn write_profile(path: &Path, token: &str) -> io::Result<()> {
    write_atomic(path, token.as_bytes(), |temporary, path| {
        fs::hard_link(temporary, path)?;
        let _ = fs::remove_file(temporary);
        Ok(())
    })
}

fn write_atomic(
    path: &Path,
    bytes: &[u8],
    publish: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary)?;
    let result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = result.and_then(|()| publish(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Case {
        name: String,
        slots: Vec<Option<FixtureStack>>,
        operation: String,
        source: usize,
        destination: usize,
        quantity: u32,
        accepted: bool,
        expected: Vec<Option<FixtureStack>>,
    }

    #[derive(Deserialize)]
    struct FixtureStack {
        item_id: String,
        quantity: NonZeroU32,
    }

    fn from_fixture(slots: Vec<Option<FixtureStack>>) -> Inventory {
        assert_eq!(slots.len(), SLOTS);
        Inventory::from_slots(
            slots
                .into_iter()
                .map(|slot| {
                    slot.map(|stack| ItemStack {
                        id: stack.item_id,
                        quantity: stack.quantity,
                    })
                })
                .collect(),
            limit,
        )
        .unwrap()
    }

    #[test]
    fn shared_inventory_cases() {
        let cases: Vec<Case> =
            serde_json::from_str(include_str!("../../proto/inventory-cases.json")).unwrap();
        for case in cases {
            let from = case.source;
            let to = case.destination;
            let mut inventory = from_fixture(case.slots);
            let result = if case.operation == "add" {
                inventory.try_add(COIN, NonZeroU32::new(case.quantity).unwrap(), limit)
            } else {
                let command = match case.operation.as_str() {
                    "move" => InventoryCommand::Move { from, to },
                    "swap" => InventoryCommand::Swap { from, to },
                    "split" => InventoryCommand::Split {
                        from,
                        to,
                        quantity: NonZeroU32::new(case.quantity).unwrap(),
                    },
                    "merge" => InventoryCommand::Merge { from, to },
                    operation => panic!("unknown test operation {operation}"),
                };
                inventory.apply(command, limit)
            };
            assert_eq!(result.is_ok(), case.accepted, "{}", case.name);
            assert_eq!(inventory, from_fixture(case.expected), "{}", case.name);
        }
    }

    #[test]
    fn local_save_restores_pickup_and_inventory_together() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory =
            std::env::temp_dir().join(format!("topdown-local-test-{}-{nonce}", std::process::id()));
        let path = directory.join("local.json");
        let mut level = Level::parse(crate::level::LOCAL_MAP).unwrap();
        let key = save_key(&level, false);
        assert_eq!(key, "courtyard-v1");
        // Seed an existing v1 save without depending on the current serializer.
        fs::create_dir_all(&directory).unwrap();
        let inventory_json = r#"{"version":1,"slots":[{"id":"coin","quantity":3},null,null,null,null,null,null,null]}"#;
        fs::write(&path, format!(
            r#"{{"version":1,"map":"courtyard-v1","opened":["west-lockbox"],"inventory":{inventory_json}}}"#
        )).unwrap();
        let save = SaveFile::open(&path, key.clone()).unwrap();
        assert_eq!(
            SaveFile::open(&directory.join(".").join("local.json"), key.clone())
                .err()
                .expect("second writer should be rejected")
                .kind(),
            io::ErrorKind::WouldBlock
        );
        let (opened, mut inventory) = save.load(&level).unwrap();
        assert!(opened.contains("west-lockbox"));
        assert_eq!(inventory.slots()[0].as_ref().unwrap().quantity, LOOT);
        inventory.try_add(COIN, LOOT, limit).unwrap();
        save.save(&opened, &inventory).unwrap();
        drop(save);
        assert_eq!(
            SaveFile::open(&path, key).unwrap().load(&level).unwrap(),
            (opened, inventory)
        );
        level.version += 1;
        assert!(
            SaveFile::open(&path, save_key(&level, false))
                .unwrap()
                .load(&level)
                .is_err()
        );
        let generated = crate::generation::generate_level(42).unwrap();
        assert_eq!(save_key(&generated, true), "generated-v1-000000000000002a");
        let profile = directory.join("profile");
        write_profile(&profile, "first token").unwrap();
        assert_eq!(
            write_profile(&profile, "second token").unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read_to_string(profile).unwrap(), "first token");
        fs::remove_dir_all(directory).unwrap();
    }
}

#[cfg(test)]
#[test]
fn decoder_local_save_cases() {
    let level = Level::parse(crate::level::LOCAL_MAP).unwrap();
    let inventory = Inventory::new(SLOTS);
    let valid = serde_json::to_vec(&LocalSave {
        version: 1,
        map: level.id.clone(),
        opened: vec!["west-lockbox".into()],
        inventory: serde_json::from_slice(&inventory.to_json().unwrap()).unwrap(),
    })
    .unwrap();
    let wrong_map = br#"{"version":1,"map":"other","opened":[],"inventory":{"version":1,"slots":[null,null,null,null,null,null,null,null]}}"#;
    assert_eq!(
        decode_local(&valid, &level.id, &level).unwrap().1,
        inventory
    );
    assert!(decode_local(wrong_map, &level.id, &level).is_err());
    crate::decoder_cases::exercise(&[&valid, wrong_map], 256 * 1024, |_, bytes| {
        if let Ok((opened, inventory)) = decode_local(bytes, &level.id, &level) {
            assert!(opened.iter().all(|id| level.has_chest(id)));
            assert_eq!(inventory.slots().len(), SLOTS);
            assert_eq!(
                Inventory::from_json(&inventory.to_json().unwrap(), limit).unwrap(),
                inventory
            );
        }
    });
}
