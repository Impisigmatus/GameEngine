#[path = "../support/embedded_assets.rs"]
mod embedded_assets;

use std::{
    cell::RefCell,
    error::Error,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
};

use embedded_assets::EmbeddedAssets;
use game_engine::{
    AssetId, AssetStore, Context, Engine, Game, InputButton, KeyCode, LocaleCatalog, Localizer,
    OrthographicCamera, Renderer, SystemClipboard, UiAxis, UiContainer, UiDrawItem, UiDrawList,
    UiId, UiModal, UiNineSlice, UiPanel, UiRect, UiScrollState, UiTextEditState, UiTheme, UiWidget,
    UiWidgetEvent, UiWidgetKind, UiWidgetResponse, UiWidgetState, UiWidgets, UnicodeTextRun, Vec2,
    World, logical_viewport,
};
use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;

const LANGUAGE: UiId = UiId(1);
const NAME: UiId = UiId(2);
const VOLUME: UiId = UiId(3);
const FULLSCREEN: UiId = UiId(4);
const DIALOG: UiId = UiId(5);
const EXIT: UiId = UiId(6);
const MODAL: UiId = UiId(7);
const SAVE: UiId = UiId(8);
const CANCEL: UiId = UiId(9);
const ORDER: [UiId; 8] = [
    LANGUAGE, NAME, VOLUME, FULLSCREEN, DIALOG, EXIT, SAVE, CANCEL,
];

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    locale: String,
    name: String,
    volume: f32,
    fullscreen: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            locale: "en".into(),
            name: "Player".into(),
            volume: 0.7,
            fullscreen: false,
        }
    }
}

struct Demo {
    _fixtures: EmbeddedAssets,
    assets: AssetStore,
    panel: AssetId,
    settings: Settings,
    path: PathBuf,
    localizer: Localizer,
    renderer: Option<Renderer>,
    world: World,
    state: UiWidgetState,
    response: UiWidgetResponse,
    scroll: UiScrollState,
    name: UiTextEditState,
    clipboard: SystemClipboard,
    dialog: bool,
    notice: Option<&'static str>,
    error: Rc<RefCell<Option<String>>>,
}

#[derive(Clone, Copy)]
struct Layout {
    body: UiRect,
    viewport: UiRect,
    exit: UiRect,
    dialog: UiRect,
    save: UiRect,
    cancel: UiRect,
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> UiRect {
    UiRect {
        position: Vec2::new(x, y),
        size: Vec2::new(w, h),
    }
}

impl Layout {
    fn new(size: Vec2) -> Self {
        let w = (size.x - 40.0).clamp(1.0, 620.0);
        let x = (size.x - w) * 0.5;
        let h = (size.y - 36.0).max(1.0);
        let dialog_w = (size.x - 40.0).clamp(1.0, 440.0);
        let dialog_x = (size.x - dialog_w) * 0.5;
        let dialog_y = (size.y - 244.0) * 0.5;
        let actions = UiContainer {
            rect: rect(dialog_x + 22.0, dialog_y + 187.0, dialog_w - 44.0, 36.0),
            axis: UiAxis::Horizontal,
            padding: 0.0,
            gap: 22.0,
            cells: 2,
        };
        Self {
            body: rect(x, 18.0, w, h),
            viewport: rect(
                x + 16.0,
                119.0,
                (w - 32.0).max(1.0),
                (size.y - 195.0).max(1.0),
            ),
            exit: rect(x + w - 136.0, size.y - 60.0, 120.0, 34.0),
            dialog: rect(dialog_x, dialog_y, dialog_w, 244.0),
            save: actions.cell(0).unwrap_or(rect(0.0, 0.0, 0.0, 0.0)),
            cancel: actions.cell(1).unwrap_or(rect(0.0, 0.0, 0.0, 0.0)),
        }
    }
}

fn label<'a>(
    text: &'a str,
    position: Vec2,
    font_size: f32,
    max_width: Option<f32>,
) -> UnicodeTextRun<'a> {
    UnicodeTextRun {
        text,
        position,
        font_size,
        max_width,
        color: [0.88, 0.92, 0.98, 1.0],
    }
}

fn text<'a>(
    draw: &mut UiDrawList<'a>,
    text: &'a str,
    position: Vec2,
    size: f32,
    width: f32,
    clip: Option<UiRect>,
) {
    draw.push(
        UiDrawItem::Unicode(label(text, position, size, Some(width.max(1.0)))),
        clip,
    );
}

fn panel(draw: &mut UiDrawList<'_>, rect: UiRect, color: [f32; 4], clip: Option<UiRect>) {
    draw.push(UiDrawItem::Panel(UiPanel { rect, color }), clip);
}

fn sliced(draw: &mut UiDrawList<'_>, rect: UiRect, texture: AssetId) {
    draw.push(
        UiDrawItem::NineSlice(UiNineSlice {
            rect,
            texture,
            source_edges: [0.25; 4],
            edges: [12.0; 4],
        }),
        None,
    );
}

impl Demo {
    fn scroll_content_height(layout: Layout) -> f32 {
        440.0 + ((440.0 - layout.viewport.size.x).max(0.0) * 0.45).min(180.0)
    }

    fn widgets(&self, layout: Layout) -> [UiWidget; 8] {
        let viewport = layout.viewport;
        let row = |id, y, kind| UiWidget {
            id,
            rect: self.scroll.content(rect(
                viewport.position.x + 8.0,
                viewport.position.y + y,
                (viewport.size.x - 16.0).max(1.0),
                36.0,
            )),
            clip: Some(viewport),
            kind,
            modal: false,
        };
        let button = |id, rect, modal| UiWidget {
            id,
            rect,
            clip: None,
            kind: UiWidgetKind::Button,
            modal,
        };
        [
            row(LANGUAGE, 4.0, UiWidgetKind::Button),
            row(NAME, 80.0, UiWidgetKind::TextEdit),
            row(
                VOLUME,
                154.0,
                UiWidgetKind::Slider {
                    value: self.settings.volume,
                    step: 0.05,
                },
            ),
            row(
                FULLSCREEN,
                212.0,
                UiWidgetKind::Checkbox {
                    checked: self.settings.fullscreen,
                },
            ),
            row(
                DIALOG,
                Self::scroll_content_height(layout) - 48.0,
                UiWidgetKind::Button,
            ),
            button(EXIT, layout.exit, false),
            button(SAVE, layout.save, true),
            button(CANCEL, layout.cancel, true),
        ]
    }

    fn save(&mut self) -> Result<(), Box<dyn Error>> {
        self.settings.name = self.name.text().to_owned();
        write_settings(&self.path, &self.settings)?;
        self.notice = Some("saved");
        println!("Saved {} settings", self.settings.locale);
        Ok(())
    }

    fn save_locale(&mut self) -> Result<(), Box<dyn Error>> {
        let mut saved = load_settings(&self.path)?;
        saved.locale.clone_from(&self.settings.locale);
        write_settings(&self.path, &saved)?;
        self.notice = Some("saved");
        println!("Saved {} locale", saved.locale);
        Ok(())
    }

    fn stop_with_error(&self, ctx: &mut Context, error: impl std::fmt::Display) {
        self.error.replace(Some(error.to_string()));
        ctx.request_exit();
    }

    fn field_offset(&self, field: UiRect) -> f32 {
        let prefix = &self.name.text()[..self.name.caret()];
        (label(prefix, Vec2::ZERO, 18.0, None).measure().x - field.size.x + 22.0).max(0.0)
    }

    fn draw<'a>(&'a self, layout: Layout, size: Vec2, volume_text: &'a str) -> UiDrawList<'a> {
        let mut draw = UiDrawList::default();
        sliced(&mut draw, layout.body, self.panel);
        let x = layout.viewport.position.x + 8.0;
        text(
            &mut draw,
            self.localizer.text("title"),
            Vec2::new(x, 31.0),
            25.0,
            layout.viewport.size.x,
            None,
        );
        text(
            &mut draw,
            self.localizer.text("description"),
            Vec2::new(x, 67.0),
            15.0,
            layout.viewport.size.x - 16.0,
            None,
        );
        panel(&mut draw, layout.viewport, [0.018, 0.032, 0.052, 1.0], None);
        let track = rect(
            layout.viewport.position.x + layout.viewport.size.x - 6.0,
            layout.viewport.position.y + 2.0,
            4.0,
            layout.viewport.size.y - 4.0,
        );
        if let Some(thumb) =
            self.scroll
                .thumb(track, layout.viewport, Self::scroll_content_height(layout))
        {
            panel(
                &mut draw,
                thumb,
                [0.26, 0.41, 0.56, 1.0],
                Some(layout.viewport),
            );
        }
        let [
            language,
            name,
            volume,
            fullscreen,
            dialog,
            exit,
            save,
            cancel,
        ] = self.widgets(layout);
        let theme = UiTheme::default();
        for widget in [language, name, volume, fullscreen, dialog, exit] {
            theme.draw_widget(&mut draw, widget, self.response);
        }
        for (widget, key) in [(language, "language"), (dialog, "dialog"), (exit, "exit")] {
            text(
                &mut draw,
                self.localizer.text(key),
                widget.rect.position + Vec2::new(9.0, 5.0),
                17.0,
                widget.rect.size.x - 14.0,
                widget.clip,
            );
        }
        for (widget, key) in [(name, "name"), (volume, "volume")] {
            text(
                &mut draw,
                self.localizer.text(key),
                widget.rect.position + Vec2::new(0.0, -26.0),
                16.0,
                widget.rect.size.x,
                widget.clip,
            );
        }
        text(
            &mut draw,
            volume_text,
            volume.rect.position + Vec2::new(9.0, 5.0),
            17.0,
            volume.rect.size.x,
            volume.clip,
        );
        text(
            &mut draw,
            self.localizer.text("fullscreen"),
            fullscreen.rect.position + Vec2::new(36.0, 5.0),
            16.0,
            fullscreen.rect.size.x - 46.0,
            fullscreen.clip,
        );

        let clip = name.rect.intersection(layout.viewport);
        if let Some(clip) = clip {
            let value = self.name.text();
            let origin = name.rect.position + Vec2::new(8.0 - self.field_offset(name.rect), 5.0);
            let measure = |byte| label(&value[..byte], Vec2::ZERO, 18.0, None).measure().x;
            if self.response.focused == Some(NAME) && !self.dialog {
                let selection = self.name.selection();
                let start = measure(selection.start);
                let end = measure(selection.end);
                if end > start {
                    panel(
                        &mut draw,
                        rect(origin.x + start, origin.y, end - start, 24.0),
                        [0.29, 0.41, 0.68, 1.0],
                        Some(clip),
                    );
                }
                panel(
                    &mut draw,
                    rect(origin.x + measure(self.name.caret()), origin.y, 1.0, 24.0),
                    [0.95; 4],
                    Some(clip),
                );
            }
            draw.push(
                UiDrawItem::Unicode(label(value, origin, 18.0, None)),
                Some(clip),
            );
        }
        text(
            &mut draw,
            self.localizer.text("details"),
            fullscreen.rect.position + Vec2::new(0.0, 54.0),
            17.0,
            fullscreen.rect.size.x,
            fullscreen.clip,
        );
        if let Some(notice) = self.notice {
            text(
                &mut draw,
                self.localizer.text(notice),
                Vec2::new(x, layout.exit.position.y + 5.0),
                15.0,
                layout.viewport.size.x - 136.0,
                None,
            );
        }
        if self.dialog {
            panel(
                &mut draw,
                UiRect {
                    position: Vec2::ZERO,
                    size,
                },
                [0.0, 0.0, 0.0, 0.65],
                None,
            );
            sliced(&mut draw, layout.dialog, self.panel);
            let origin = layout.dialog.position + Vec2::new(22.0, 16.0);
            let width = layout.dialog.size.x - 44.0;
            text(
                &mut draw,
                self.localizer.text("dialog_title"),
                origin,
                22.0,
                width,
                Some(layout.dialog),
            );
            text(
                &mut draw,
                self.localizer.text("dialog_message"),
                origin + Vec2::new(0.0, 47.0),
                17.0,
                width,
                Some(layout.dialog),
            );
            for (widget, key) in [(save, "save"), (cancel, "cancel")] {
                theme.draw_widget(&mut draw, widget, self.response);
                text(
                    &mut draw,
                    self.localizer.text(key),
                    widget.rect.position + Vec2::new(9.0, 5.0),
                    16.0,
                    widget.rect.size.x - 16.0,
                    Some(widget.rect),
                );
            }
        }
        draw
    }
}

impl Game for Demo {
    fn start(&mut self, ctx: &mut Context) {
        let start = || -> Result<Renderer, Box<dyn Error>> {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            let mut renderer = runtime.block_on(Renderer::new(ctx.window()))?;
            renderer.load_sprite_texture(&self.assets, self.panel)?;
            Ok(renderer)
        };
        match start() {
            Ok(renderer) => self.renderer = Some(renderer),
            Err(error) => self.stop_with_error(ctx, error),
        }
    }

    fn update(&mut self, ctx: &mut Context) {
        let input = ctx.input();
        let size = logical_viewport(input.window_size(), input.scale_factor());
        let layout = Layout::new(size);
        let pressed = |key| input.button(InputButton::Key(key)).pressed;
        let content_height = Self::scroll_content_height(layout);
        if !self.dialog {
            self.scroll.update(input, layout.viewport, content_height);
            let page = f32::from(
                i8::from(pressed(KeyCode::PageDown)) - i8::from(pressed(KeyCode::PageUp)),
            );
            if page != 0.0 {
                self.scroll.set_offset(
                    self.scroll.offset() + page * layout.viewport.size.y * 0.85,
                    layout.viewport,
                    content_height,
                );
            }
        }
        let items = self.widgets(layout);
        let frame = UiWidgets {
            items: &items,
            modal: self.dialog.then_some(UiModal {
                id: MODAL,
                dismiss_on_escape: true,
            }),
        };
        self.response = self.state.update(input, &frame, &ORDER);
        ctx.set_ime_allowed(self.response.focused == Some(NAME) && !self.dialog);
        if self.response.focused == Some(NAME) && !self.dialog {
            if let Some(position) = input.cursor_position_logical()
                && input
                    .button(InputButton::Mouse(game_engine::MouseButton::Left))
                    .pressed
            {
                let field = items[1].rect;
                let x = position.x as f32 - field.position.x - 8.0 + self.field_offset(field);
                if field.intersection(layout.viewport).is_some_and(|clip| {
                    clip.contains(Vec2::new(position.x as f32, position.y as f32))
                }) {
                    let value = self.name.text();
                    let boundaries = value
                        .grapheme_indices(true)
                        .map(|(byte, _)| byte)
                        .chain(std::iter::once(value.len()))
                        .collect::<Vec<_>>();
                    let width =
                        |byte: usize| label(&value[..byte], Vec2::ZERO, 18.0, None).measure().x;
                    let right = boundaries.partition_point(|&byte| width(byte) < x);
                    let nearest = match (right.checked_sub(1), boundaries.get(right)) {
                        (None, Some(&byte)) => byte,
                        (Some(left), None) => boundaries[left],
                        (Some(left), Some(&right_byte)) => {
                            let left_byte = boundaries[left];
                            if (width(left_byte) - x).abs() <= (width(right_byte) - x).abs() {
                                left_byte
                            } else {
                                right_byte
                            }
                        }
                        (None, None) => 0,
                    };
                    self.name.set_caret(nearest, input.modifiers().shift_key());
                }
            }
            let edit = self.name.update(input, &mut self.clipboard);
            if edit.clipboard_failed {
                self.notice = Some("clipboard_error");
            }
        }
        match self.response.event {
            Some(UiWidgetEvent::Clicked(LANGUAGE)) => {
                let next = if self.localizer.locale() == "en" {
                    "ru"
                } else {
                    "en"
                };
                self.localizer
                    .set_locale(next)
                    .expect("both demo catalogs are loaded");
                self.settings.locale = next.into();
                if let Err(error) = self.save_locale() {
                    self.stop_with_error(ctx, error);
                }
            }
            Some(UiWidgetEvent::Clicked(DIALOG)) => self.dialog = true,
            Some(UiWidgetEvent::Clicked(SAVE)) => {
                self.dialog = false;
                if let Err(error) = self.save() {
                    self.stop_with_error(ctx, error);
                }
            }
            Some(UiWidgetEvent::Clicked(CANCEL) | UiWidgetEvent::Dismissed(MODAL)) => {
                self.dialog = false
            }
            Some(UiWidgetEvent::Changed(VOLUME, volume)) => self.settings.volume = volume,
            Some(UiWidgetEvent::Toggled(FULLSCREEN, value)) => self.settings.fullscreen = value,
            Some(UiWidgetEvent::Clicked(EXIT)) => ctx.request_exit(),
            _ if !self.dialog && pressed(KeyCode::Escape) => ctx.request_exit(),
            _ => {}
        }
    }

    fn render(&mut self, ctx: &mut Context) {
        let Some(mut renderer) = self.renderer.take() else {
            return;
        };
        let input = ctx.input();
        let size = logical_viewport(input.window_size(), input.scale_factor());
        let volume_text = format!("{:.0}%", self.settings.volume * 100.0);
        let frame = self.draw(Layout::new(size), size, &volume_text);
        if let Err(error) = renderer.render_sprites_with_widgets(
            [0.009, 0.016, 0.03, 1.0],
            &self.world,
            &OrthographicCamera {
                position: Vec2::ZERO,
                height: 2.0,
            },
            &[],
            &frame,
        ) {
            self.stop_with_error(ctx, error);
        }
        self.renderer = Some(renderer);
    }
}

fn settings_path() -> Result<PathBuf, Box<dyn Error>> {
    match std::env::args_os().skip(1).collect::<Vec<_>>().as_slice() {
        [] => {
            let directory = std::env::var_os("XDG_CONFIG_HOME")
                .or_else(|| std::env::var_os("APPDATA"))
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config"))
                })
                .ok_or("no configuration directory; use --settings <file>")?;
            Ok(directory.join("gameengine").join("ui-localization.json"))
        }
        [flag, file] if flag == "--settings" => Ok(PathBuf::from(file)),
        _ => Err("usage: ui-localization [--settings <file>]".into()),
    }
}

fn load_settings(path: &Path) -> Result<Settings, Box<dyn Error>> {
    match fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
        Err(error) => Err(error.into()),
    }
}

fn write_settings(path: &Path, settings: &Settings) -> Result<(), Box<dyn Error>> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&temporary, serde_json::to_vec_pretty(settings)?)?;
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(temporary);
        return Err(error.into());
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let path = settings_path()?;
    let mut settings = load_settings(&path)?;
    settings.volume = settings.volume.clamp(0.0, 1.0);
    let mut localizer = Localizer::new(LocaleCatalog::from_json(
        "en",
        include_str!("locales/en.json"),
    )?);
    localizer.insert(LocaleCatalog::from_json(
        "ru",
        include_str!("locales/ru.json"),
    )?);
    if localizer.set_locale(&settings.locale).is_err() {
        settings.locale = localizer.locale().into();
    }
    let fixtures = EmbeddedAssets::new(&[("panel.png", include_bytes!("panel.png"))])?;
    let mut assets = AssetStore::new(fixtures.path());
    let panel = assets.load("panel.png")?;
    let error = Rc::new(RefCell::new(None));
    let name = UiTextEditState::new(settings.name.clone());
    Engine::new()
        .with_title("UI and Localization")
        .with_size(700, 500)
        .run(Demo {
            _fixtures: fixtures,
            assets,
            panel,
            settings,
            path,
            localizer,
            renderer: None,
            world: World::new(),
            state: UiWidgetState::default(),
            response: UiWidgetResponse::default(),
            scroll: UiScrollState::default(),
            name,
            clipboard: SystemClipboard::default(),
            dialog: false,
            notice: None,
            error: Rc::clone(&error),
        })?;
    if let Some(error) = error.take() {
        return Err(error.into());
    }
    Ok(())
}
