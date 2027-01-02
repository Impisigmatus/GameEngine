use game_engine::{Inventory, InventoryCommand};
use std::num::NonZeroU32;

#[test]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let limit = |id: &str| {
        if id == "coin" {
            NonZeroU32::new(16)
        } else {
            None
        }
    };
    let mut inventory = Inventory::new(2);
    inventory.try_add("coin", NonZeroU32::new(3).unwrap(), limit)?;
    inventory.apply(
        InventoryCommand::Split {
            from: 0,
            to: 1,
            quantity: NonZeroU32::new(1).unwrap(),
        },
        limit,
    )?;
    let saved = inventory.to_json()?;
    let restored = Inventory::from_json(&saved, limit)?;
    assert_eq!(restored.slots(), inventory.slots());
    println!("{}", String::from_utf8(saved)?);
    Ok(())
}
