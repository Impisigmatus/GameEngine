#[path = "../moving-sprite/window.rs"]
mod window;

use game_engine::{
    OrthographicCamera, TextRun, UiButton, UiFrame, UiId, UiItem, UiRect, UiResponse, UiWidget,
    UiWidgetEvent, UiWidgetKind, UiWidgetState, UiWidgets, Vec2, World,
};
use serde::{Deserialize, Serialize};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const OPTION: UiId = UiId(1);
const SAVE: UiId = UiId(2);

#[derive(Default, Deserialize, Serialize)]
struct Settings {
    bright: bool,
}

fn load(path: &Path) -> Result<Settings, Box<dyn std::error::Error>> {
    match std::fs::read(path) {
        Ok(data) => Ok(serde_json::from_slice(&data)?),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Settings::default()),
        Err(error) => Err(error.into()),
    }
}

fn save(path: &Path, settings: &Settings) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&temporary, serde_json::to_vec_pretty(settings)?)?;
    if let Err(error) = std::fs::rename(&temporary, path) {
        let _ = std::fs::remove_file(temporary);
        return Err(error.into());
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("build/settings-menu.json"));
    let settings = load(&path)?;
    let world = World::new();
    window::run(
        "Settings menu",
        |_| {
            Ok((
                UiWidgetState::default(),
                Settings {
                    bright: settings.bright,
                },
                "SAVE".to_owned(),
            ))
        },
        |_, _| {},
        move |renderer, (focus, settings, status), ctx| {
            let widgets = [
                UiWidget {
                    id: OPTION,
                    rect: rectangle(26.0),
                    clip: None,
                    kind: UiWidgetKind::Checkbox {
                        checked: settings.bright,
                    },
                    modal: false,
                },
                UiWidget {
                    id: SAVE,
                    rect: rectangle(88.0),
                    clip: None,
                    kind: UiWidgetKind::Button,
                    modal: false,
                },
            ];
            let state = focus.update(
                ctx.input(),
                &UiWidgets {
                    items: &widgets,
                    modal: None,
                },
                &[OPTION, SAVE],
            );
            match state.event {
                Some(UiWidgetEvent::Toggled(OPTION, bright)) => {
                    settings.bright = bright;
                    *status = "SAVE".into();
                }
                Some(UiWidgetEvent::Clicked(SAVE)) => match save(&path, settings) {
                    Ok(()) => *status = "SAVED".into(),
                    Err(error) => {
                        eprintln!("Could not save settings: {error}");
                        *status = "SAVE FAILED".into();
                    }
                },
                _ => {}
            }
            let option = if settings.bright {
                "BRIGHT: ON"
            } else {
                "BRIGHT: OFF"
            };
            let frame = UiFrame {
                items: widgets
                    .iter()
                    .zip([option, status.as_str()])
                    .map(|(widget, label)| {
                        let color = if state.focused == Some(widget.id) {
                            [0.20, 0.38, 0.60, 1.0]
                        } else {
                            [0.10, 0.18, 0.29, 1.0]
                        };
                        UiItem::Button(UiButton {
                            id: widget.id,
                            rect: widget.rect,
                            label: TextRun {
                                text: label,
                                position: widget.rect.position + Vec2::new(12.0, 16.0),
                                scale: 2.0,
                                color: [1.0; 4],
                            },
                            normal: color,
                            hovered: color,
                            pressed: color,
                        })
                    })
                    .collect(),
            };
            let background = if settings.bright {
                [0.22, 0.31, 0.43, 1.0]
            } else {
                [0.03, 0.05, 0.08, 1.0]
            };
            renderer.render_sprites_with_ui(
                background,
                &world,
                &OrthographicCamera {
                    position: Vec2::ZERO,
                    height: 2.0,
                },
                &[],
                &frame,
                UiResponse::default(),
            )
        },
    )
}

fn rectangle(top: f32) -> UiRect {
    UiRect {
        position: Vec2::new(26.0, top),
        size: Vec2::new(210.0, 48.0),
    }
}
