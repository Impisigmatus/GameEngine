use std::num::NonZeroU32;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// A game-defined identifier which remains stable across saves.
pub type ItemId = String;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ItemStack {
    pub id: ItemId,
    pub quantity: NonZeroU32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InventoryCommand {
    Move {
        from: usize,
        to: usize,
    },
    Swap {
        from: usize,
        to: usize,
    },
    Split {
        from: usize,
        to: usize,
        quantity: NonZeroU32,
    },
    Merge {
        from: usize,
        to: usize,
    },
}

#[derive(Debug, Error)]
pub enum InventoryError {
    #[error("invalid inventory slot")]
    Slot,
    #[error("empty inventory source")]
    Empty,
    #[error("incompatible destination or quantity")]
    Destination,
    #[error("unknown item or invalid stack size")]
    Item,
    #[error("insufficient inventory capacity")]
    Capacity,
    #[error("unsupported inventory version {0}")]
    Version(u32),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// Fixed-size slots. A rejected operation leaves all slots intact.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Inventory {
    slots: Vec<Option<ItemStack>>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct InventoryDocument {
    version: u32,
    slots: Vec<Option<ItemStack>>,
}

impl Inventory {
    pub fn new(slot_count: usize) -> Self {
        Self {
            slots: vec![None; slot_count],
        }
    }

    pub fn slots(&self) -> &[Option<ItemStack>] {
        &self.slots
    }

    pub fn from_slots(
        slots: Vec<Option<ItemStack>>,
        limit: impl Fn(&str) -> Option<NonZeroU32>,
    ) -> Result<Self, InventoryError> {
        for stack in slots.iter().flatten() {
            if stack.id.is_empty() || limit(&stack.id).is_none_or(|max| stack.quantity > max) {
                return Err(InventoryError::Item);
            }
        }
        Ok(Self { slots })
    }

    /// Fill existing matching stacks first, then empty slots in index order.
    pub fn try_add(
        &mut self,
        id: &str,
        quantity: NonZeroU32,
        limit: impl Fn(&str) -> Option<NonZeroU32>,
    ) -> Result<(), InventoryError> {
        let max = limit(id)
            .filter(|_| !id.is_empty())
            .ok_or(InventoryError::Item)?
            .get();
        let capacity =
            self.slots
                .iter()
                .try_fold(0u32, |capacity, slot| -> Result<u32, InventoryError> {
                    let available = match slot {
                        None => max,
                        Some(stack) if stack.id == id => max
                            .checked_sub(stack.quantity.get())
                            .ok_or(InventoryError::Item)?,
                        _ => 0,
                    };
                    Ok(capacity.saturating_add(available))
                })?;
        let mut remaining = quantity.get();
        if capacity < remaining {
            return Err(InventoryError::Capacity);
        }
        for stack in self
            .slots
            .iter_mut()
            .flatten()
            .filter(|stack| stack.id == id)
        {
            let added = remaining.min(max.saturating_sub(stack.quantity.get()));
            stack.quantity = stack.quantity.saturating_add(added);
            remaining -= added;
        }
        for slot in self.slots.iter_mut().filter(|slot| slot.is_none()) {
            let Some(added) = NonZeroU32::new(remaining.min(max)) else {
                break;
            };
            *slot = Some(ItemStack {
                id: id.into(),
                quantity: added,
            });
            remaining -= added.get();
        }
        Ok(())
    }

    pub fn apply(
        &mut self,
        command: InventoryCommand,
        limit: impl Fn(&str) -> Option<NonZeroU32>,
    ) -> Result<(), InventoryError> {
        use InventoryCommand::{Merge, Move, Split, Swap};
        let (from, to) = match command {
            Move { from, to } | Swap { from, to } | Split { from, to, .. } | Merge { from, to } => {
                (from, to)
            }
        };
        if from == to || from >= self.slots.len() || to >= self.slots.len() {
            return Err(InventoryError::Slot);
        }
        let source = self.slots[from].as_ref().ok_or(InventoryError::Empty)?;
        let destination = self.slots[to].as_ref();
        let source_limit = limit(&source.id).ok_or(InventoryError::Item)?;
        let validate_stack = |stack: &ItemStack, max: NonZeroU32| {
            if stack.quantity > max {
                return Err(InventoryError::Item);
            }
            Ok(())
        };
        match command {
            Move { .. } if destination.is_none() => {
                validate_stack(source, source_limit)?;
                self.slots.swap(from, to);
            }
            Swap { .. } if let Some(destination) = destination => {
                validate_stack(source, source_limit)?;
                validate_stack(
                    destination,
                    limit(&destination.id).ok_or(InventoryError::Item)?,
                )?;
                self.slots.swap(from, to);
            }
            Split { quantity, .. } if destination.is_none() && quantity < source.quantity => {
                let remainder = NonZeroU32::new(source.quantity.get() - quantity.get()).unwrap();
                if quantity > source_limit || remainder > source_limit {
                    return Err(InventoryError::Capacity);
                }
                self.slots[to] = Some(ItemStack {
                    id: source.id.clone(),
                    quantity,
                });
                self.slots[from].as_mut().unwrap().quantity = remainder;
            }
            Merge { .. } => {
                let destination = destination
                    .filter(|stack| stack.id == source.id)
                    .ok_or(InventoryError::Destination)?;
                let sum = destination
                    .quantity
                    .checked_add(source.quantity.get())
                    .filter(|sum| *sum <= source_limit)
                    .ok_or(InventoryError::Capacity)?;
                self.slots[to].as_mut().unwrap().quantity = sum;
                self.slots[from] = None;
            }
            _ => return Err(InventoryError::Destination),
        }
        Ok(())
    }

    pub fn to_json(&self) -> Result<Vec<u8>, InventoryError> {
        Ok(serde_json::to_vec(&InventoryDocument {
            version: 1,
            slots: self.slots.clone(),
        })?)
    }

    pub fn from_json(
        bytes: &[u8],
        limit: impl Fn(&str) -> Option<NonZeroU32>,
    ) -> Result<Self, InventoryError> {
        let document: InventoryDocument = serde_json::from_slice(bytes)?;
        if document.version != 1 {
            return Err(InventoryError::Version(document.version));
        }
        Self::from_slots(document.slots, limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applying_a_new_stack_limit_checks_each_modified_stack() {
        let quantity = |value| NonZeroU32::new(value).unwrap();
        let original_limit = |_: &str| Some(quantity(8));
        let new_limit = |_: &str| Some(quantity(3));
        let mut inventory = Inventory::new(2);
        inventory
            .try_add("coin", quantity(6), original_limit)
            .unwrap();
        let original = inventory.clone();
        assert!(inventory.try_add("coin", quantity(1), new_limit).is_err());
        assert!(
            inventory
                .apply(InventoryCommand::Move { from: 0, to: 1 }, new_limit)
                .is_err()
        );
        assert!(
            inventory
                .apply(
                    InventoryCommand::Split {
                        from: 0,
                        to: 1,
                        quantity: quantity(2)
                    },
                    new_limit
                )
                .is_err()
        );
        assert_eq!(inventory, original);
        inventory
            .apply(
                InventoryCommand::Split {
                    from: 0,
                    to: 1,
                    quantity: quantity(3),
                },
                new_limit,
            )
            .unwrap();
    }
}
