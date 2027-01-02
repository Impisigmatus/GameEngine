use game_engine::{TextRun, UiButton, UiFrame, UiId, UiItem, UiPanel, UiRect, Vec2};

use crate::mission::Phase;

pub const RESTART: UiId = UiId(1);
pub const CHECKPOINT: UiId = UiId(2);
pub const EXIT: UiId = UiId(5);

pub fn screen(phase: Phase, viewport: Vec2, checkpoint: bool) -> Option<UiFrame<'static>> {
    let (title, description, accent) = match phase {
        Phase::Escaped => (
            "MISSION COMPLETE",
            "The cat brought the sausage home.",
            [0.40, 0.92, 0.75, 1.0],
        ),
        Phase::Caught => (
            "MISSION FAILED",
            "The guard caught the cat.",
            [1.0, 0.49, 0.36, 1.0],
        ),
        _ => return None,
    };
    let mut buttons = vec![(RESTART, "START OVER / ENTER")];
    if phase == Phase::Caught && checkpoint {
        buttons.push((CHECKPOINT, "RETRY CHECKPOINT"));
    }
    buttons.push((EXIT, "EXIT GAME"));
    Some(panel(viewport, title, description, accent, &buttons))
}

pub const START: UiId = UiId(3);
pub const CONTINUE: UiId = UiId(4);

pub fn menu(viewport: Vec2, resumable: bool, checkpoint: bool) -> UiFrame<'static> {
    let gold = [0.96, 0.77, 0.36, 1.0];
    let buttons: &[(UiId, &str)] = if resumable {
        &[
            (CONTINUE, "RESUME"),
            (START, "NEW GAME"),
            (EXIT, "EXIT GAME"),
        ]
    } else if checkpoint {
        &[
            (CONTINUE, "CONTINUE"),
            (START, "NEW GAME"),
            (EXIT, "EXIT GAME"),
        ]
    } else {
        &[(START, "START GAME"), (EXIT, "EXIT GAME")]
    };
    panel(
        viewport,
        "NIGHT SHIFT",
        "F2 Graphics / Esc Exit",
        gold,
        buttons,
    )
}

fn panel(
    viewport: Vec2,
    title: &'static str,
    description: &'static str,
    accent: [f32; 4],
    buttons: &[(UiId, &'static str)],
) -> UiFrame<'static> {
    let height = 200.0 + 44.0 * buttons.len().saturating_sub(2) as f32;
    let scale = ((viewport.x - 32.0) / 476.0)
        .min((viewport.y - 32.0) / height)
        .clamp(0.1, 1.45);
    let size = Vec2::new(476.0, height) * scale;
    let origin = (viewport - size) * 0.5;
    let mut items = vec![
        UiItem::Panel(UiPanel {
            rect: UiRect {
                position: Vec2::ZERO,
                size: viewport,
            },
            color: [0.005, 0.012, 0.022, 0.79],
        }),
        UiItem::Panel(UiPanel {
            rect: UiRect {
                position: origin,
                size,
            },
            color: [0.022, 0.043, 0.065, 1.0],
        }),
        UiItem::Text(TextRun {
            text: title,
            position: origin + Vec2::new(24.0, 26.0) * scale,
            scale: 3.2 * scale,
            color: accent,
        }),
        UiItem::Text(TextRun {
            text: description,
            position: origin + Vec2::new(24.0, 68.0) * scale,
            scale: 1.7 * scale,
            color: [0.80, 0.90, 0.95, 1.0],
        }),
    ];
    let button = |id, text, y| {
        UiItem::Button(UiButton {
            id,
            rect: UiRect {
                position: origin + Vec2::new(24.0, y) * scale,
                size: Vec2::new(428.0, 38.0) * scale,
            },
            label: TextRun {
                text,
                position: origin + Vec2::new(38.0, y + 11.0) * scale,
                scale: 2.0 * scale,
                color: [0.93, 0.97, 1.0, 1.0],
            },
            normal: [0.06, 0.15, 0.21, 1.0],
            hovered: [0.10, 0.24, 0.31, 1.0],
            pressed: [0.04, 0.10, 0.16, 1.0],
        })
    };
    for (index, &(id, label)) in buttons.iter().enumerate() {
        items.push(button(id, label, 98.0 + index as f32 * 44.0));
    }
    UiFrame { items }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_menu_offers_actions_for_the_current_session() {
        let viewport = Vec2::new(640.0, 360.0);
        for (resume, checkpoint, expected) in [
            (false, false, vec!["START GAME", "EXIT GAME"]),
            (false, true, vec!["CONTINUE", "NEW GAME", "EXIT GAME"]),
            (true, false, vec!["RESUME", "NEW GAME", "EXIT GAME"]),
        ] {
            let frame = menu(viewport, resume, checkpoint);
            let labels: Vec<_> = frame
                .items
                .iter()
                .filter_map(|item| match item {
                    UiItem::Button(button) => Some(button.label.text),
                    _ => None,
                })
                .collect();
            assert_eq!(labels, expected);
        }
    }

    #[test]
    fn both_endings_offer_restart_and_only_defeat_offers_checkpoint() {
        let viewport = Vec2::new(640.0, 360.0);
        for (phase, expected) in [
            (Phase::Escaped, vec![RESTART, EXIT]),
            (Phase::Caught, vec![RESTART, CHECKPOINT, EXIT]),
        ] {
            let frame = screen(phase, viewport, true).unwrap();
            let buttons: Vec<_> = frame
                .items
                .iter()
                .filter_map(|item| match item {
                    UiItem::Button(button) => Some(button.id),
                    _ => None,
                })
                .collect();
            assert_eq!(buttons, expected);
        }
        assert!(screen(Phase::Returning, viewport, true).is_none());
    }
}
